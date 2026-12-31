//! Whether another build of Pacer has taken the place of the one that this process runs.
//!
//! A wait goes on for hours, and an update puts a new file where it was started from. The daemon
//! ends then and the new one starts, from whose looks the old program must read nothing
//! (`look.rs`): so the wait goes on as the new program (`wait/goes_on.rs`).

use std::path::PathBuf;

use pacer_update::Program;

pub struct Newer {
    /// This program, as it was at the start.
    program: Program,
    /// The file that it last tried to go on as. Whoever succeeds is that one.
    tried: Option<(u64, u64)>,
}

impl Newer {
    /// Asked at the start: later another file can lie there.
    pub fn at_the_start() -> Option<Self> {
        let program = Program::running().ok()?;
        Some(Self {
            program,
            tried: None,
        })
    }

    /// The path of the build to go on as, once for each. `runs` says which file the daemon runs,
    /// and is asked only where another file lies there. That a file changed proves nothing: it
    /// can be half a copy, or one that this computer does not start. That the daemon runs it
    /// proves that it is whole and starts.
    pub fn found(&mut self, runs: impl FnOnce() -> Option<(u64, u64)>) -> Option<PathBuf> {
        let tried = self.tried;
        let there = self.program.successors();
        let mut there = there.filter(|(_, file)| Some(*file) != tried).peekable();
        there.peek()?;
        let running = runs()?;
        let (path, file) = there.find(|(_, file)| *file == running)?;
        let path = path.to_owned();
        self.tried = Some(file);
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, symlink};
    use std::path::Path;

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("pacer-newer-{}-{name}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir_all(&folder).unwrap();
            Self(folder.canonicalize().unwrap())
        }

        /// Puts a new file there, as an update does, and says which it is.
        fn put(&self, name: &str) -> (u64, u64) {
            let (new, path) = (self.0.join("new"), self.0.join(name));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&new, "a program").unwrap();
            fs::rename(&new, &path).unwrap();
            let about = fs::metadata(path).unwrap();
            (about.dev(), about.ino())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn started_from(path: &Path) -> Newer {
        Newer {
            program: Program::started_from(path).unwrap(),
            tried: None,
        }
    }

    #[test]
    fn it_goes_on_only_as_the_file_that_the_daemon_runs() {
        let folder = Folder::new("daemon");
        let path = folder.0.join("pacer");
        // One is kept beside, or the system could give its number to the next.
        let old = folder.put("pacer");
        fs::hard_link(&path, folder.0.join("old")).unwrap();
        let mut newer = started_from(&path);
        let asked = Cell::new(0);
        let mut found = |runs: Option<(u64, u64)>| {
            newer.found(|| {
                asked.set(asked.get() + 1);
                runs
            })
        };
        // Nothing was replaced: the daemon is not asked, whatever it runs.
        assert_eq!(found(Some((1, 1))), None);
        assert_eq!(asked.get(), 0);

        let new = folder.put("pacer");
        fs::hard_link(&path, folder.0.join("second")).unwrap();
        assert_eq!(found(None), None, "no daemon, or one that does not say");
        assert_eq!(found(Some(old)), None, "the daemon is still the old one");
        assert_eq!(found(Some((1, 1))), None, "a daemon from elsewhere");
        assert_eq!(asked.get(), 3);
        assert_eq!(found(Some(new)), Some(path.clone()));
        // It is still here, so that could not be done, and is not tried again.
        assert_eq!(found(Some(new)), None);
        assert_eq!(asked.get(), 4);

        // Another update is another try.
        let next = folder.put("pacer");
        assert_eq!(found(Some(new)), None);
        assert_eq!(found(Some(next)), Some(path.clone()));
        fs::remove_file(&path).unwrap();
        assert_eq!(found(Some(next)), None);
    }

    /// As `brew upgrade` does it: a folder for each version, and a link to the one in use.
    #[test]
    fn it_goes_on_by_the_link_that_it_was_started_through() {
        let folder = Folder::new("link");
        let (first, second) = (folder.put("1/pacer"), folder.put("2/pacer"));
        let link = folder.0.join("pacer");
        symlink(folder.0.join("1/pacer"), &link).unwrap();
        let mut newer = started_from(&link);
        assert_eq!(newer.found(|| Some(second)), None);
        fs::remove_file(&link).unwrap();
        symlink(folder.0.join("2/pacer"), &link).unwrap();
        assert_eq!(newer.found(|| Some(first)), None);
        assert_eq!(newer.found(|| Some(second)), Some(link));
    }
}
