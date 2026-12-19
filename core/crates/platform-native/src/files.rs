//! Changing a file that is somebody else's: all of it or nothing, and as theirs as it
//! was before.

use std::ffi::{CString, OsString};
use std::fmt;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};

/// Why a file was not changed. It is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// It or its folder may not be written, as with a file that a tool like Nix or a
    /// dotfile manager looks after.
    ReadOnly,
    /// It belongs to another user.
    OtherOwner,
    /// It has more than one name, and only one of them would lead to the new file.
    ManyNames,
    /// Its name leads nowhere.
    DeadLink,
    /// A folder, a pipe or something else.
    NoFile,
    /// It is not what was shown any more.
    Changed,
    Failed(ErrorKind),
}

impl From<io::Error> for Kept {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Self::ReadOnly,
            kind => Self::Failed(kind),
        }
    }
}

impl fmt::Display for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly => f.write_str("it is read-only"),
            Self::OtherOwner => f.write_str("it belongs to another user"),
            Self::ManyNames => f.write_str("the file has several names (hard links)"),
            Self::DeadLink => f.write_str("it is a link that leads nowhere"),
            Self::NoFile => f.write_str("it is not a file"),
            Self::Changed => f.write_str("it changed in the meantime"),
            Self::Failed(kind) => write!(f, "{kind}"),
        }
    }
}

/// A file by its own place: where links lead to, so that they stay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnPlace {
    pub path: PathBuf,
    /// `None` when there is no file yet.
    pub text: Option<Vec<u8>>,
    /// Who may do what with it. A new one is for the person alone.
    pub mode: u32,
}

impl OwnPlace {
    pub fn of(path: &Path) -> Result<Self, Kept> {
        let found = match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // Its folder may still be reached through a link.
                let path = match (path.parent().map(fs::canonicalize), path.file_name()) {
                    (Some(Ok(folder)), Some(name)) => folder.join(name),
                    _ => path.to_owned(),
                };
                return Ok(Self {
                    path,
                    text: None,
                    mode: 0o600,
                });
            }
            found => found?,
        };
        let path = match fs::canonicalize(path) {
            Err(error) if found.is_symlink() && error.kind() == ErrorKind::NotFound => {
                return Err(Kept::DeadLink);
            }
            path => path?,
        };
        let found = fs::metadata(&path)?;
        if !found.is_file() {
            return Err(Kept::NoFile);
        }
        Ok(Self {
            text: Some(fs::read(&path)?),
            mode: found.mode() & 0o7777,
            path,
        })
    }

    /// Whether [`replace`](Self::replace) has a chance, for saying so beforehand.
    pub fn can_change(&self) -> Result<(), Kept> {
        let folder = self.path.parent().ok_or(Kept::NoFile)?;
        if let Ok(found) = fs::metadata(&self.path) {
            // By its mode and not by trying: root may write everything, and a file
            // made read-only was meant to stay as it is.
            if found.mode() & 0o200 == 0 {
                return Err(Kept::ReadOnly);
            }
            if found.uid() != user() {
                return Err(Kept::OtherOwner);
            }
            if found.nlink() > 1 {
                return Err(Kept::ManyNames);
            }
        }
        match nearest(folder) {
            Some(folder) if may_write(folder) => Ok(()),
            _ => Err(Kept::ReadOnly),
        }
    }

    /// Puts `new` in its place in one step, with the group it had and the mode that is
    /// said here, if it is still what was read. `None` deletes it.
    pub fn replace(&self, new: Option<&[u8]>) -> Result<(), Kept> {
        self.can_change()?;
        let was = match fs::metadata(&self.path) {
            Ok(found) => Some(found),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let Some(new) = new else {
            self.is_as_read()?;
            fs::remove_file(&self.path)?;
            return Ok(());
        };
        let beside = beside(&self.path);
        let written = self.write_beside(&beside, new, was.as_ref());
        // What was left to do: nothing between the look and the step but the two calls.
        let done = written
            .and_then(|()| self.is_as_read())
            .and_then(|()| Ok(fs::rename(&beside, &self.path)?));
        if done.is_err() {
            let _ = fs::remove_file(&beside);
        }
        done?;
        keep_names(&self.path);
        Ok(())
    }

    fn write_beside(
        &self,
        beside: &Path,
        new: &[u8],
        was: Option<&fs::Metadata>,
    ) -> Result<(), Kept> {
        // Of a Pacer that was killed. Only one at a time is at it.
        match fs::remove_file(beside) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        // Settings can have tokens in them, so nobody else ever sees them, also before
        // the file has the mode it is to have.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(beside)?;
        if let Some(was) = was
            && file.metadata()?.gid() != was.gid()
        {
            fchown(&file, None, Some(was.gid())).map_err(|_| Kept::OtherOwner)?;
        }
        file.set_permissions(Permissions::from_mode(self.mode))?;
        file.write_all(new)?;
        // Or a power cut could leave the new name with nothing in it.
        file.sync_all()?;
        Ok(())
    }

    fn is_as_read(&self) -> Result<(), Kept> {
        let now = match File::open(&self.path) {
            Ok(mut file) => {
                let mut text = vec![];
                file.read_to_end(&mut text)?;
                Some(text)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        (now == self.text).then_some(()).ok_or(Kept::Changed)
    }
}

/// Puts a file of Pacer's own in its place in one step. Whoever is reading or running
/// the old one goes on with that.
pub fn put(path: &Path, text: &[u8], mode: u32) -> io::Result<()> {
    let beside = beside(path);
    match fs::remove_file(&beside) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&beside)?;
        // Whatever the umask took.
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(text)?;
        file.sync_all()?;
        // A program that is being written cannot be started.
        drop(file);
        fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written?;
    keep_names(path);
    Ok(())
}

/// Makes a folder and those above it, for the person alone.
pub fn make_folder(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Always the same name, so that one left by a Pacer that was killed is found.
fn beside(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".pacer-new");
    path.with_file_name(name)
}

/// A name is on the disk once its folder is. Nothing is wrong when that fails.
fn keep_names(path: &Path) {
    if let Some(Ok(folder)) = path.parent().map(File::open) {
        let _ = folder.sync_all();
    }
}

/// The folder, or the first one above it that is there.
fn nearest(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|folder| folder.is_dir())
}

/// The user this process runs as.
pub fn user() -> u32 {
    // SAFETY: takes nothing, and cannot fail.
    unsafe { libc::geteuid() }
}

/// Whether files can be made and renamed in `folder`, with everything the system goes
/// by: modes, lists of access, and drives that are read-only.
pub fn may_write(folder: &Path) -> bool {
    let Ok(folder) = CString::new(folder.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a C string that lives through the call.
    unsafe { libc::access(folder.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::{env, process};

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "pacer-files-{}-{}",
                process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = env::temp_dir().join(name);
            fs::create_dir_all(&path).expect("a folder");
            Self(fs::canonicalize(path).expect("its place"))
        }

        fn file(&self, name: &str, text: &str, mode: u32) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, text).expect("written");
            fs::set_permissions(&path, Permissions::from_mode(mode)).expect("a mode");
            path
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0)
                .expect("listed")
                .map(|it| {
                    it.expect("there")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("there").mode() & 0o777
    }

    #[test]
    fn a_link_stays_and_the_file_behind_it_changes() {
        let folder = Folder::new();
        let real = folder.file("real.json", "old", 0o640);
        let link = folder.0.join("link.json");
        symlink("real.json", &link).expect("a link");
        let place = OwnPlace::of(&link).expect("a file");
        assert_eq!(place.text.as_deref(), Some(&b"old"[..]));
        place.replace(Some(b"new")).expect("replaced");
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&real).expect("text"), "new");
        assert_eq!(mode(&real), 0o640);
        assert_eq!(folder.names(), ["link.json", "real.json"]);
    }

    #[test]
    fn a_new_file_is_for_the_person_alone_and_goes_again() {
        let folder = Folder::new();
        let path = folder.0.join("new.json");
        let place = OwnPlace::of(&path).expect("no file yet");
        assert_eq!(place.text, None);
        // What a Pacer that was killed left there.
        folder.file(".new.json.pacer-new", "half", 0o600);
        place.replace(Some(b"new")).expect("made");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(place.replace(Some(b"newer")), Err(Kept::Changed));
        let place = OwnPlace::of(&path).expect("a file");
        place.replace(None).expect("deleted");
        assert!(folder.names().is_empty());
    }

    #[test]
    fn what_changed_since_is_kept() {
        let folder = Folder::new();
        let path = folder.file("a.json", "old", 0o600);
        let place = OwnPlace::of(&path).expect("a file");
        fs::write(&path, "theirs").expect("written");
        assert_eq!(place.replace(Some(b"new")), Err(Kept::Changed));
        assert_eq!(place.replace(None), Err(Kept::Changed));
        assert_eq!(fs::read_to_string(&path).expect("text"), "theirs");
        assert_eq!(folder.names(), ["a.json"]);
    }

    #[test]
    fn what_may_not_be_changed_is_known_before() {
        let folder = Folder::new();
        let store = folder.file("store.json", "old", 0o444);
        let link = folder.0.join("settings.json");
        symlink(&store, &link).expect("a link");
        let place = OwnPlace::of(&link).expect("a file");
        assert_eq!(place.can_change(), Err(Kept::ReadOnly));
        assert_eq!(place.replace(Some(b"new")), Err(Kept::ReadOnly));

        let one = folder.file("one.json", "old", 0o600);
        fs::hard_link(&one, folder.0.join("two.json")).expect("a second name");
        let place = OwnPlace::of(&one).expect("a file");
        assert_eq!(place.can_change(), Err(Kept::ManyNames));

        let nowhere = folder.0.join("nowhere.json");
        symlink("/nonexistent/x.json", &nowhere).expect("a link");
        assert_eq!(OwnPlace::of(&nowhere), Err(Kept::DeadLink));
        assert_eq!(OwnPlace::of(&folder.0), Err(Kept::NoFile));
        if user() != 0 {
            let system = OwnPlace::of(Path::new("/etc/hosts")).expect("a file");
            assert_eq!(system.can_change(), Err(Kept::OtherOwner));
            fs::set_permissions(&folder.0, Permissions::from_mode(0o500)).expect("a mode");
            let place = OwnPlace::of(&folder.0.join("new.json")).expect("no file yet");
            assert_eq!(place.can_change(), Err(Kept::ReadOnly));
        }
    }

    #[test]
    fn a_file_of_our_own_is_there_whole() {
        let folder = Folder::new();
        let path = folder.0.join("program");
        put(&path, b"one", 0o700).expect("put");
        let mut open = File::open(&path).expect("open");
        put(&path, b"two", 0o700).expect("put");
        let mut text = String::new();
        open.read_to_string(&mut text).expect("read");
        assert_eq!(text, "one");
        assert_eq!(fs::read(&path).expect("read"), b"two");
        assert_eq!(mode(&path), 0o700);
        assert_eq!(folder.names(), ["program"]);
        assert!(put(&folder.0.join("no/program"), b"", 0o700).is_err());
    }
}
