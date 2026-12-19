//! On the real system, so these wait: until a change is told, and never longer than
//! [`LONG`].

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use pacer_ports::{Clock, PlatformError, WatchGuard, Watcher};

use super::SystemWatcher;
use crate::SystemClock;

const LONG: Duration = Duration::from_secs(10);
type Told = Receiver<Result<Vec<PathBuf>, PlatformError>>;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("pacer-watch-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        // The system tells of paths without links, and a Mac's temporary folder is one.
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn watching(folder: &Folder) -> (WatchGuard, Told) {
    let (tell, told) = channel();
    let changed = move |change: Result<&[PathBuf], PlatformError>| {
        let _ = tell.send(change.map(<[_]>::to_vec));
    };
    let guard = SystemWatcher.watch(std::slice::from_ref(&folder.0), Box::new(changed));
    (guard.unwrap(), told)
}

/// Waits until `path`, or a folder it is in, was told.
fn hear(told: &Told, path: &Path) {
    loop {
        let paths = told.recv_timeout(LONG).expect("nothing was told").unwrap();
        if paths.iter().any(|it| path.starts_with(it)) {
            return;
        }
    }
}

fn append(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new();
    let mut file = file.append(true).create(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

#[test]
fn a_file_is_told_of_when_it_is_made_written_and_removed() {
    let folder = Folder::new("file");
    let old = folder.0.join("old.jsonl");
    append(&old, "before\n");
    let (guard, told) = watching(&folder);
    append(&old, "after\n");
    hear(&told, &old);
    let new = folder.0.join("new.jsonl");
    append(&new, "first\n");
    hear(&told, &new);
    fs::remove_file(&old).unwrap();
    hear(&told, &old);

    drop(guard);
    while told.try_recv().is_ok() {}
    append(&new, "nobody listens\n");
    SystemClock.sleep(Duration::from_millis(500));
    assert!(told.try_recv().is_err());
}

#[test]
fn folders_made_later_are_watched_too() {
    let folder = Folder::new("later");
    let (_guard, told) = watching(&folder);
    let deep = folder.0.join("project/session/agents");
    fs::create_dir_all(&deep).unwrap();
    let file = deep.join("one.jsonl");
    append(&file, "first\n");
    hear(&told, &file);
    // Long after it was made, so that only a watch on it can tell.
    SystemClock.sleep(Duration::from_millis(500));
    while told.try_recv().is_ok() {}
    append(&file, "second\n");
    hear(&told, &file);

    // Renamed, it is told under its new name.
    let moved = folder.0.join("renamed");
    fs::rename(folder.0.join("project"), &moved).unwrap();
    SystemClock.sleep(Duration::from_millis(500));
    while told.try_recv().is_ok() {}
    let file = moved.join("session/agents/one.jsonl");
    append(&file, "third\n");
    hear(&told, &file);
}

#[test]
fn a_folder_that_goes_away_ends_it() {
    let folder = Folder::new("gone");
    let (_guard, told) = watching(&folder);
    fs::remove_dir_all(&folder.0).unwrap();
    while told.recv_timeout(LONG).expect("nothing was told").is_ok() {}

    let missing = folder.0.join("never there");
    let never = SystemWatcher.watch(&[missing], Box::new(|_| {}));
    assert!(never.is_err());
}
