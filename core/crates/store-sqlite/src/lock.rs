//! The right to write, as locks of the operating system and not as a row: the
//! system lets go of them however a process ends, and nobody has to find out
//! whether the writer a row names is still alive.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use pacer_ports::{StoreError, StoreResult, WriterRole};

use crate::error::io;

/// Held by whoever writes.
const WRITER: &str = "writer.lock";
/// Held by a daemon as well, so that whoever finds the first one taken can tell.
/// The role is not written into a file: what a killed writer left there would be
/// read as the next one's.
const DAEMON: &str = "daemon.lock";

/// Held while a new store is made. Not the first one: a daemon that makes the store
/// and stays its writer would keep whoever waits to make it waiting for good.
const MAKER: &str = "new.lock";

#[derive(Debug)]
pub struct WriterLock {
    daemon: Option<File>,
    writer: File,
}

impl Drop for WriterLock {
    /// The daemon's first. The other way round, the next writer could be taken for the
    /// daemon that is leaving, and nobody would wait for it.
    ///
    /// Unlocked and not just closed: a process that another thread is starting has a
    /// copy of every open file for a moment, and the lock would last as long.
    fn drop(&mut self) {
        for file in self.daemon.iter().chain([&self.writer]) {
            let _ = file.unlock(); // closing it, which comes next, does the same
        }
    }
}

impl WriterLock {
    /// The lock, or [`StoreError::Busy`] at once.
    pub fn take(folder: &Path, role: WriterRole) -> StoreResult<Self> {
        Self::take_with(folder, role, File::try_lock)
    }

    fn take_with(
        folder: &Path,
        role: WriterRole,
        try_lock: fn(&File) -> Result<(), TryLockError>,
    ) -> StoreResult<Self> {
        let writer = open(folder, WRITER)?;
        match try_lock(&writer) {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::Busy(holder(folder)?)),
            Err(TryLockError::Error(error)) => return Err(io("locking the store")(error)),
        }
        // Some network and shared file systems grant every lock to everyone. Two
        // writers would then count the same thing twice.
        if try_lock(&open(folder, WRITER)?).is_ok() {
            return Err(StoreError::Failed {
                what: "locking the store, on a file system without working locks,",
                code: None,
            });
        }
        let daemon = match role {
            WriterRole::Command => None,
            WriterRole::Daemon => {
                let daemon = open(folder, DAEMON)?;
                // Waits at most for someone to ask, which takes no time.
                daemon.lock().map_err(io("locking the store"))?;
                Some(daemon)
            }
        };
        Ok(Self { daemon, writer })
    }
}

/// Waits to be the only one that makes a new store, which takes milliseconds.
pub fn only_maker(folder: &Path) -> StoreResult<File> {
    let maker = open(folder, MAKER)?;
    maker.lock().map_err(io("locking the store"))?;
    Ok(maker)
}

/// Who has it. A daemon that is just starting is still taken for a command, so
/// whoever asks waits and then asks again.
fn holder(folder: &Path) -> StoreResult<WriterRole> {
    match open(folder, DAEMON)?.try_lock_shared() {
        Err(TryLockError::WouldBlock) => Ok(WriterRole::Daemon),
        _ => Ok(WriterRole::Command),
    }
}

fn open(folder: &Path, name: &str) -> StoreResult<File> {
    private(OpenOptions::new().read(true).write(true).create(true))
        .open(folder.join(name))
        .map_err(io("opening the store's lock"))
}

/// Files only their owner can read: what someone works on is nobody else's business.
pub fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn who_finds_it_taken_learns_by_whom() {
        let folder = Folder::new();
        let busy = |role| match WriterLock::take(folder.path(), role) {
            Err(StoreError::Busy(holder)) => holder,
            other => panic!("{other:?}"),
        };
        for role in [WriterRole::Daemon, WriterRole::Command, WriterRole::Daemon] {
            let held = WriterLock::take(folder.path(), role).unwrap();
            assert_eq!(busy(WriterRole::Daemon), role);
            assert_eq!(busy(WriterRole::Command), role);
            drop(held);
        }
    }

    #[test]
    fn locks_that_lock_nobody_out_are_not_trusted() {
        let folder = Folder::new();
        let granted_to_all = |_: &File| Ok(());
        let taken = WriterLock::take_with(folder.path(), WriterRole::Command, granted_to_all);
        let Err(error) = taken else {
            panic!("took a lock that does nothing")
        };
        assert!(error.to_string().contains("without working locks"));
        let unsupported =
            |_: &File| Err(TryLockError::Error(std::io::Error::from_raw_os_error(45)));
        let taken = WriterLock::take_with(folder.path(), WriterRole::Command, unsupported);
        assert!(matches!(
            taken.err(),
            Some(StoreError::Failed { code: Some(45), .. })
        ));
    }
}
