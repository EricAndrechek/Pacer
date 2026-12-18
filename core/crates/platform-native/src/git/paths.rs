//! Paths as git, agents and Windows write them.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

/// More than any of git's small files holds.
const MOST: u64 = 1 << 20;

/// Where systems mount other disks, and how many folders below it one disk is.
const DISKS: [(&str, usize); 6] = [
    ("/Volumes", 1),
    ("/mnt", 1),
    ("/run/media", 2),
    ("/media", 2),
    ("/net", 1),
    ("/Network", 1),
];

/// Places the system clears by itself.
const TEMPORARY: [&str; 8] = [
    "/tmp",
    "/private/tmp",
    "/var/tmp",
    "/private/var/tmp",
    "/var/folders",
    "/private/var/folders",
    "/dev/shm",
    "/run/user",
];

/// A folder's path on this system. `None` for one that begins nowhere.
pub fn native(path: &str) -> Option<PathBuf> {
    let path = PathBuf::from(from_windows(path).as_ref());
    path.is_absolute().then_some(path)
}

/// A path out of one of git's files. Windows' git and the one inside WSL can
/// work on the same folders, and each writes its own kind of path.
pub fn from_git(path: &str) -> PathBuf {
    PathBuf::from(from_windows(path).as_ref())
}

/// `C:/w/app` is `/mnt/c/w/app` in WSL, and `//wsl$/Ubuntu/w/app` is `/w/app`.
fn from_windows(path: &str) -> Cow<'_, str> {
    if cfg!(windows) {
        return path.into();
    }
    let slashed = path.replace('\\', "/");
    let lower = slashed.to_ascii_lowercase();
    for host in ["//wsl$/", "//wsl.localhost/"] {
        if lower.starts_with(host) {
            let inside = &slashed[host.len()..];
            return match inside.split_once('/') {
                Some((_, path)) => format!("/{path}").into(),
                None => "/".into(),
            };
        }
    }
    match lower.as_bytes() {
        [drive @ b'a'..=b'z', b':', b'/', ..] => {
            format!("/mnt/{}/{}", char::from(*drive), &slashed[3..]).into()
        }
        _ => path.into(),
    }
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub fn is_temporary(path: &Path) -> bool {
    let system = std::env::temp_dir();
    // Set to a folder of one's own, as some do, it still says where temporary
    // things go; set to `/` it says nothing.
    let system = (system.components().count() > 1).then_some(system);
    let windows = || text(path).contains("/AppData/Local/Temp/");
    TEMPORARY.iter().any(|place| path.starts_with(place))
        || system.is_some_and(|place| path.starts_with(place))
        || windows()
}

/// Whether a path that was not found would be on a disk that is not there now.
/// What is on it is not gone.
pub fn is_on_missing_disk(path: &Path) -> bool {
    let Some((place, below)) = DISKS.iter().find(|(place, _)| path.starts_with(place)) else {
        return false;
    };
    let levels = Path::new(place).components().count() + below;
    let disk: PathBuf = path.components().take(levels).collect();
    // An empty folder is where a disk would be.
    fs::read_dir(disk).map_or(true, |mut inside| inside.next().is_none())
}

/// The real path of a folder that is gone: that of the folder still there around
/// it, and what was below.
pub fn where_it_was(path: &Path) -> PathBuf {
    for around in path.ancestors().skip(1) {
        if let (Ok(real), Ok(below)) = (fs::canonicalize(around), path.strip_prefix(around)) {
            return real.join(below);
        }
    }
    path.to_owned()
}

/// The first line of a small file of git's.
pub fn read_line(file: &Path) -> io::Result<String> {
    let text = read_text(file)?;
    Ok(text.lines().next().unwrap_or_default().trim().to_owned())
}

pub fn read_text(file: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    File::open(file)?.take(MOST).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Where a `.git` that is a file points: `gitdir: <path>`.
pub fn read_pointer(file: &Path) -> io::Result<Option<PathBuf>> {
    let line = read_line(file)?;
    Ok(line.strip_prefix("gitdir:").map(|target| {
        let around = file.parent().unwrap_or(file);
        tidy(&around.join(from_git(target.trim())))
    }))
}

/// Takes `..` out of a path that may not exist any more.
fn tidy(path: &Path) -> PathBuf {
    let mut tidy = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                tidy.pop();
            }
            part => tidy.push(part),
        }
    }
    tidy
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn windows_paths_are_read_as_wsl_has_them() {
        for (path, expected) in [
            ("C:/w/app/.git/worktrees/x", "/mnt/c/w/app/.git/worktrees/x"),
            ("d:\\w\\app", "/mnt/d/w/app"),
            ("//wsl$/Ubuntu/w/app", "/w/app"),
            ("\\\\wsl.localhost\\Ubuntu-24.04\\w\\app", "/w/app"),
            ("//wsl$/Ubuntu", "/"),
            ("/w/a\\b", "/w/a\\b"),
        ] {
            assert_eq!(native(path), Some(PathBuf::from(expected)), "{path}");
        }
        for path in ["", "w/app", "../app", "~", "C:app"] {
            assert_eq!(native(path), None, "{path}");
        }
        assert_eq!(from_git("../.."), PathBuf::from("../.."));
        assert_eq!(tidy(Path::new("/w/app/../x/./y")), PathBuf::from("/w/x/y"));
    }

    #[test]
    fn a_missing_disk_is_not_an_empty_one() {
        let missing = |path: &str| is_on_missing_disk(Path::new(path));
        assert!(missing("/Volumes/No such disk 7/w/app"));
        assert!(missing("/mnt/no-such-disk-7/w/app"));
        assert!(missing("/media/nobody/no-such-disk-7/app"));
        assert!(!missing("/no-such-folder-7/app"));
    }

    #[test]
    fn temporary_places() {
        for path in [
            "/tmp/x",
            "/private/tmp/x/y",
            "/var/folders/a/b/T/x",
            "/dev/shm/x",
        ] {
            assert!(is_temporary(Path::new(path)), "{path}");
        }
        assert!(is_temporary(&std::env::temp_dir().join("x")));
        for path in ["/", "/w/tmp/x", "/tmpfiles/x"] {
            assert!(!is_temporary(Path::new(path)), "{path}");
        }
    }
}
