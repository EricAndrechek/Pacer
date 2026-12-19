//! From a signed feed's entry to the program on disk.
//!
//! The new file is made beside the old one, under a name of its own, and takes its
//! place in one step as the last thing that happens. Until then the old one is not
//! touched, so there is nothing to undo: a process killed at any point leaves at
//! most a hidden file, which the next update removes.

use std::fs::{self, File};
use std::hash::{BuildHasher as _, RandomState};
use std::io;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_ports::{Clock, PlatformError};

use crate::updater::TryOut;
use crate::{Build, Network, Program, UpdateError, Version};

const PREFIX: &str = ".pacer-update-";

/// A file somebody has open for writing cannot be started. Nobody has this one, but a
/// process that another thread is starting at this moment holds a copy of everything
/// for an instant.
const TEXT_BUSY: i32 = 26;

/// A new program on its way. Dropped before it has landed, it is gone.
struct Arriving(PathBuf);

impl Arriving {
    /// Readable by nobody else until it is known to be ours.
    fn create(folder: &Path) -> io::Result<(Self, File)> {
        let name = RandomState::new().hash_one(std::process::id());
        let path = folder.join(format!("{PREFIX}{name:016x}"));
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok((Self(path), file))
    }
}

impl Drop for Arriving {
    fn drop(&mut self) {
        // Once it has landed there is nothing by this name.
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) struct Installer<'a> {
    pub network: &'a Network,
    pub clock: &'a dyn Clock,
    pub try_out: &'a TryOut,
}

impl Installer<'_> {
    pub fn install(
        &self,
        program: &Program,
        version: Version,
        build: &Build,
    ) -> Result<(), UpdateError> {
        let disk = UpdateError::disk;
        if program.is_replaced() {
            return Err(UpdateError::AlreadyReplaced);
        }
        let folder = program.path().parent().unwrap_or(Path::new("/"));
        remove_leftovers(folder);
        let (new, mut file) =
            Arriving::create(folder).map_err(disk("writing in the program's folder"))?;
        let hash = self.network.build(&build.url, build.size, &mut file)?;
        if hash != build.sha256 {
            return Err(UpdateError::BuildNotOurs);
        }
        let mode = fs::metadata(program.path())
            .map_err(|_| UpdateError::AlreadyReplaced)?
            .permissions()
            .mode();
        file.set_permissions(fs::Permissions::from_mode(mode & 0o777))
            .map_err(disk("making the new version a program"))?;
        // Before it gets its name: after a power cut the name must not lead to a file
        // whose contents never reached the disk.
        file.sync_all().map_err(disk("writing the new version"))?;
        drop(file);
        self.try_out(&new.0, version)?;
        // The download took a while. Someone else's newer file stays.
        if program.is_replaced() {
            return Err(UpdateError::AlreadyReplaced);
        }
        fs::rename(&new.0, program.path()).map_err(disk("putting the new version in place"))?;
        // It is in place whether or not the folder can be told to write itself down.
        let _ = File::open(folder).and_then(|folder| folder.sync_all());
        Ok(())
    }

    /// The right file can still be the wrong program: for another processor, for a
    /// newer kernel, on a disk that starts none, or a build that calls itself something
    /// else and would be updated again for ever.
    fn try_out(&self, new: &Path, version: Version) -> Result<(), UpdateError> {
        let mut tries = 0;
        let says = loop {
            tries += 1;
            match (self.try_out)(new) {
                Err(PlatformError::Failed {
                    code: Some(TEXT_BUSY),
                    ..
                }) if tries < 10 => self.clock.sleep(Duration::from_millis(100)),
                answer => break answer.unwrap_or_default(),
            }
        };
        let named = says.split_whitespace().nth(1);
        if named != Some(version.to_string().as_str()) {
            return Err(UpdateError::BuildDoesNotRun { version });
        }
        Ok(())
    }
}

/// Of updates that were killed. Called by whoever holds the lock; and where two do not
/// share one (two data folders, one program), the other's file has another name, and
/// losing it means that its update fails and is tried again.
fn remove_leftovers(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(PREFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}
