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
    put_beside(path, text, mode, File::sync_all)?;
    keep_names(path);
    Ok(())
}

/// The same for what is made again when it is not as it should be, such as after a power cut.
/// So the disk may take its time, which is most of the work. Says whether there was anything
/// to do: not when the file is there with that text.
pub fn put_if_new(path: &Path, text: &[u8], mode: u32) -> io::Result<bool> {
    if fs::read(path).is_ok_and(|was| was == text) {
        return Ok(false);
    }
    put_beside(path, text, mode, |_| Ok(()))?;
    Ok(true)
}

fn put_beside(
    path: &Path,
    text: &[u8],
    mode: u32,
    finish: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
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
        finish(&file)?;
        // A program that is being written cannot be started.
        drop(file);
        fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&beside);
    }
    written
}

/// Gives a file that is there the time of now, and changes nothing in it: that it is still
/// kept, to whoever looks at when it was written. One that is not there is not made.
#[allow(clippy::disallowed_methods)] // the time a file has, which is the system's own
pub fn touch(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_modified(std::time::SystemTime::now())
}

/// Whether a file was written, or [`touch`]ed, within this time. Also where its time cannot be
/// told or is to come, as after a clock was set back; not where it is not there.
#[allow(clippy::disallowed_methods)] // the time a file has, which is the system's own
pub fn is_written_within(path: &Path, time: std::time::Duration) -> bool {
    path.metadata().is_ok_and(|file| {
        let written = file.modified().ok();
        let ago = written.and_then(|at| at.elapsed().ok());
        ago.is_none_or(|ago| ago < time)
    })
}

/// Makes a folder and those above it, for the person alone.
pub fn make_folder(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Opens the file at `path` as `how` says, and only a file: never through a link at the end of
/// its name, and never a pipe or a device, whose opening could wait for ever. Where a link or
/// such a thing is, somebody else put it there: what Pacer keeps it writes beside and renames,
/// which replaces a link and follows none. A daemon opens these for the commands it runs for
/// others (`core/docs/gate.md`, "The small program"), and must not be led elsewhere by a link
/// that one of them put in the folder.
pub fn open_plain(path: &Path, how: &mut OpenOptions) -> io::Result<File> {
    let file = how
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::from(ErrorKind::InvalidInput));
    }
    Ok(file)
}

/// All that is in the file at `path`, opened by [`open_plain`].
pub fn read_plain(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = open_plain(path, OpenOptions::new().read(true))?;
    let mut all = Vec::new();
    file.read_to_end(&mut all)?;
    Ok(all)
}

/// Whether the disk that `path` is on takes `Work` and `work` for one name, as a Mac's does
/// unless it was made otherwise. Where a Mac does not say, as for what is not there, it does:
/// whoever asks compares names that differ in nothing else.
pub fn takes_any_case(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: a C string that lives through the call.
        unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) != 1 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

/// A socket at `path` that keeps one connection waiting and no more, which it never takes:
/// for a test of a daemon too busy to take another. On Linux the next one to connect waits
/// for as long as a send of its may wait (and for ever where nothing says how long that is);
/// a Mac takes it, and nothing answers.
#[cfg(feature = "testing")]
pub fn too_busy_at(
    path: &Path,
) -> io::Result<(
    std::os::unix::net::UnixListener,
    std::os::unix::net::UnixStream,
)> {
    use std::os::fd::AsRawFd;
    let listener = std::os::unix::net::UnixListener::bind(path)?;
    // SAFETY: the descriptor is the listener's, open for as long as it is.
    if unsafe { libc::listen(listener.as_raw_fd(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let waiting = std::os::unix::net::UnixStream::connect(path)?;
    Ok((listener, waiting))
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

/// Why a folder is no place for what only its owner should be able to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsafe {
    /// Another user owns it.
    OtherOwner,
    /// Its group or everybody may write in it.
    OthersMayWrite,
    /// A folder above it lets somebody else take it away and put another in its place.
    SwapAbove(PathBuf),
}

/// What is wrong with `folder` as a home for files that other programs are told to run. `None`
/// when all is well.
pub fn unsafe_for_own(folder: &Path) -> Option<Unsafe> {
    // A folder that is not there yet is made by whoever asks, for them alone: what matters is
    // the one it is made in.
    let existing = folder.ancestors().find(|folder| folder.exists())?;
    let found = fs::metadata(existing).ok().filter(fs::Metadata::is_dir)?;
    let is_made = existing != folder;
    if !is_made {
        if found.uid() != user() {
            return Some(Unsafe::OtherOwner);
        }
        if found.mode() & 0o022 != 0 {
            return Some(Unsafe::OthersMayWrite);
        }
    }
    let real = fs::canonicalize(existing).ok()?;
    let mut below = (!is_made).then(|| real.clone());
    let skipped = usize::from(!is_made);
    for above in real.ancestors().skip(skipped) {
        let Ok(found) = fs::metadata(above) else {
            continue;
        };
        // Its owner can always replace what is in it, root's own is no worry.
        let owner_swaps = found.uid() != user() && found.uid() != 0;
        // A group of one's own is no other. A group that many share is.
        let in_group = found.mode() & 0o020 != 0 && !is_private_group(found.gid());
        let may_write = found.mode() & 0o002 != 0 || in_group;
        // In a folder with the sticky bit, like /tmp, only what is one's own is safe.
        let is_sticky = found.mode() & 0o1000 != 0;
        let is_mine = below
            .as_ref()
            .is_none_or(|below| fs::metadata(below).is_ok_and(|found| found.uid() == user()));
        if owner_swaps || may_write && !(is_sticky && is_mine) {
            return Some(Unsafe::SwapAbove(above.to_owned()));
        }
        below = Some(above.to_owned());
    }
    None
}

/// Narrows a folder of the person's own that others may look into.
pub fn keep_to_owner(folder: &Path) -> io::Result<()> {
    let found = fs::metadata(folder)?;
    if found.uid() == user() && found.mode() & 0o077 != 0 {
        fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Whether nobody but the person is in the group `gid`. The groups of some systems are all of
/// the users' (`users`, `staff`), and a folder that is open to the group is then open to all.
fn is_private_group(gid: u32) -> bool {
    let read = |name: &str| fs::read_to_string(name).unwrap_or_default();
    group_is_private(gid, user(), &read("/etc/group"), &read("/etc/passwd"))
}

/// `group_text` and `passwd_text` are the contents of /etc/group and /etc/passwd.
fn group_is_private(gid: u32, uid: u32, group_text: &str, passwd_text: &str) -> bool {
    // The group made for each user, with the number of the user: the usual one.
    if gid == uid {
        return true;
    }
    let field = |line: &str, at: usize| line.split(':').nth(at).map(str::to_owned);
    let number = |line: &str, at: usize| field(line, at).and_then(|text| text.parse::<u32>().ok());
    let me = passwd_text
        .lines()
        .find(|line| number(line, 2) == Some(uid))
        .and_then(|line| field(line, 0));
    // Somebody else has it as their own group.
    let others = passwd_text
        .lines()
        .any(|line| number(line, 3) == Some(gid) && number(line, 2) != Some(uid));
    if others {
        return false;
    }
    let Some(line) = group_text.lines().find(|line| number(line, 2) == Some(gid)) else {
        // Not known: not one's own.
        return false;
    };
    let members = field(line, 3).unwrap_or_default();
    let mut members = members.split(',').filter(|name| !name.is_empty());
    members.all(|name| Some(name) == me.as_deref())
}

/// The user this process runs as.
pub fn user() -> u32 {
    // SAFETY: takes nothing, and cannot fail.
    unsafe { libc::geteuid() }
}

/// The user that the process at the other end of `socket` ran as when it connected, as the
/// system says: not anything that it says itself.
#[cfg(target_os = "macos")]
pub fn user_at_the_other_end(socket: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let (mut user, mut group) = (0, 0);
    // SAFETY: the descriptor is open for as long as `socket` is, and both numbers live
    // through the call.
    let done = unsafe { libc::getpeereid(socket.as_raw_fd(), &raw mut user, &raw mut group) };
    if done != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(user)
}

#[cfg(target_os = "linux")]
pub fn user_at_the_other_end(socket: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut said = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>())
        .map_err(|_| io::Error::from(ErrorKind::InvalidInput))?;
    // SAFETY: `said` has room for what is asked for, and `size` says how much that is.
    let done = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut said).cast(),
            &raw mut size,
        )
    };
    if done != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(said.uid)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn user_at_the_other_end(_: &std::os::unix::net::UnixStream) -> io::Result<u32> {
    Err(ErrorKind::Unsupported.into())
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

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_other_end_of_a_socket_is_this_user() {
        let (one, other) = std::os::unix::net::UnixStream::pair().unwrap();
        assert_eq!(user_at_the_other_end(&one).unwrap(), user());
        assert_eq!(user_at_the_other_end(&other).unwrap(), user());
    }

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

    /// The daemon says that it still keeps a file that says nothing new.
    #[test]
    fn a_touch_changes_the_time_and_nothing_else() {
        let folder = Folder::new();
        let path = folder.file("room.json", "kept", 0o600);
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(long_ago))
            .expect("an old time");
        touch(&path).expect("touched");
        let modified = fs::metadata(&path)
            .and_then(|it| it.modified())
            .expect("a time");
        assert!(modified > long_ago);
        assert_eq!(fs::read_to_string(&path).expect("text"), "kept");
        assert_eq!(mode(&path), 0o600);
        // One that was taken away is not made again.
        fs::remove_file(&path).expect("taken away");
        assert_eq!(
            touch(&path).map_err(|it| it.kind()),
            Err(ErrorKind::NotFound)
        );
        assert!(folder.names().is_empty());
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

    #[test]
    fn a_file_that_is_as_it_should_be_is_left_alone() {
        let folder = Folder::new();
        let path = folder.0.join("file");
        let number = || fs::metadata(&path).expect("there").ino();
        assert!(put_if_new(&path, b"one", 0o600).expect("put"));
        assert_eq!(mode(&path), 0o600);
        let first = number();
        assert!(!put_if_new(&path, b"one", 0o600).expect("looked"));
        assert_eq!(number(), first);
        let _open = File::open(&path).expect("open"); // or the next may have its number
        assert!(put_if_new(&path, b"two", 0o600).expect("put"));
        assert_ne!(number(), first);
        assert_eq!(fs::read(&path).expect("read"), b"two");
        assert_eq!(folder.names(), ["file"]);
    }

    fn made(folder: &Path, name: &str, mode: u32) -> PathBuf {
        let path = folder.join(name);
        fs::create_dir_all(&path).expect("a folder");
        fs::set_permissions(&path, Permissions::from_mode(mode)).expect("a mode");
        path
    }

    #[test]
    fn a_folder_is_for_its_owner_when_nobody_else_can_change_it_or_swap_it() {
        let folder = Folder::new();
        assert_eq!(unsafe_for_own(&folder.0.join("nowhere")), None);
        assert_eq!(unsafe_for_own(&made(&folder.0, "own", 0o700)), None);
        // Others looking in is for the person to narrow, not a danger.
        assert_eq!(unsafe_for_own(&made(&folder.0, "looked", 0o755)), None);
        let wide = made(&folder.0, "wide", 0o777);
        assert_eq!(unsafe_for_own(&wide), Some(Unsafe::OthersMayWrite));
        let group = made(&folder.0, "group", 0o770);
        assert_eq!(unsafe_for_own(&group), Some(Unsafe::OthersMayWrite));

        // Inside a folder that others change, it can be taken away and another put there.
        let open = made(&folder.0, "open", 0o777);
        let inside = made(&open, "pacer", 0o700);
        assert_eq!(
            unsafe_for_own(&inside),
            Some(Unsafe::SwapAbove(open.clone()))
        );
        // One that is not there yet would be made in it.
        let next = open.join("next");
        assert_eq!(unsafe_for_own(&next), Some(Unsafe::SwapAbove(open.clone())));
        // Not with the sticky bit, which lets everybody take away their own only: /tmp.
        fs::set_permissions(&open, Permissions::from_mode(0o1777)).expect("a mode");
        assert_eq!(unsafe_for_own(&inside), None);
        assert_eq!(unsafe_for_own(&next), None);
        // And what is below a link is below where it leads.
        let link = folder.0.join("link");
        symlink(&inside, &link).expect("a link");
        assert_eq!(unsafe_for_own(&link), None);
        fs::set_permissions(&open, Permissions::from_mode(0o777)).expect("a mode");
        assert_eq!(unsafe_for_own(&link), Some(Unsafe::SwapAbove(open.clone())));
        fs::set_permissions(&open, Permissions::from_mode(0o700)).expect("a mode");

        if user() != 0 {
            assert_eq!(unsafe_for_own(Path::new("/usr")), Some(Unsafe::OtherOwner));
        }
    }

    #[test]
    fn a_group_is_a_persons_own_only_when_nobody_else_is_in_it() {
        let passwd = "root:x:0:0::/root:/bin/sh\nann:x:1000:1000::/home/ann:/bin/sh\n\
                      bob:x:1001:100::/home/bob:/bin/sh\ncy:x:1002:100::/home/cy:/bin/sh\n\
                      di:x:1003:2000::/home/di:/bin/sh\n";
        let groups = "ann:x:1000:\nusers:x:100:\nstaff:x:50:ann\nshared:x:2000:di,ann\n\
                      solo:x:3000:bob\n";
        // Of one's own: by the number, or by there being nobody else.
        assert!(group_is_private(1000, 1000, groups, passwd));
        assert!(group_is_private(3000, 1001, groups, passwd));
        // Shared as the first group of others, or by a list.
        assert!(!group_is_private(100, 1001, groups, passwd));
        assert!(!group_is_private(2000, 1000, groups, passwd));
        assert!(!group_is_private(2000, 1003, groups, passwd));
        // A group that is not known is not one's own, and neither is one that has bob.
        assert!(!group_is_private(4000, 1000, groups, passwd));
        assert!(!group_is_private(3000, 1000, groups, passwd));
        // The first group of the person alone, with no entry in the list of groups at all.
        assert!(!group_is_private(1000, 1003, groups, passwd));
    }

    #[test]
    fn a_folder_of_ones_own_is_narrowed_and_no_other() {
        let folder = Folder::new();
        let looked = made(&folder.0, "looked", 0o755);
        keep_to_owner(&looked).expect("narrowed");
        assert_eq!(mode(&looked), 0o700);
        if user() != 0 {
            let before = mode(Path::new("/usr"));
            keep_to_owner(Path::new("/usr")).expect("left");
            assert_eq!(mode(Path::new("/usr")), before);
        }
        assert!(keep_to_owner(&folder.0.join("nowhere")).is_err());
    }
}
