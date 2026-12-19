//! The file this program was started from.

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

pub struct Program {
    path: PathBuf,
    /// Device and number of the file. A path can hold another one a moment later.
    file: (u64, u64),
}

impl Program {
    /// Ask once, at the start, and keep the answer: after an update the path leads to
    /// another file.
    pub fn running() -> io::Result<Self> {
        let path = fs::canonicalize(env::current_exe()?)?;
        Self::at(path)
    }

    pub(crate) fn at(path: PathBuf) -> io::Result<Self> {
        let file = id(&path)?;
        Ok(Self { path, file })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Another version lies where this one was started from: an update by us, by a
    /// person in another window or by a package manager. Whoever runs for long asks
    /// this now and then, finishes its work and ends, and is started again as the new
    /// one.
    pub fn is_replaced(&self) -> bool {
        id(&self.path).ok() != Some(self.file)
    }
}

fn id(path: &Path) -> io::Result<(u64, u64)> {
    let found = fs::symlink_metadata(path)?;
    Ok((found.dev(), found.ino()))
}
