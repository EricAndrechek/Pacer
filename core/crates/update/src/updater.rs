use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;

use pacer_domain::UtcMs;
use pacer_ports::{Clock, PlatformError};

use crate::choice::choose;
use crate::install::Installer;
use crate::{
    Asked, Choice, Feed, Network, Origin, Program, TrustedKeys, UpdateError, Version, open, target,
};

const LOCK: &str = "update.lock";
/// For each channel, when the newest feed this machine has seen was signed.
const SEEN: &str = "update-seen.json";

/// Runs the program at this path once, with `--version` and nothing else, and gives
/// back what it printed. It must not wait for ever: a broken program may never end.
/// Only the platform crate may start a process, so whoever builds an [`Updater`]
/// passes this in.
pub type TryOut = dyn Fn(&Path) -> Result<String, PlatformError> + Send + Sync;

pub struct Updater<'a> {
    pub program: &'a Program,
    pub running: Version,
    /// Where the install script's note is, if there is one ([`crate::RECEIPT`]).
    pub receipt: &'a Path,
    /// Pacer's data folder.
    pub data: &'a Path,
    pub keys: &'a TrustedKeys,
    pub channel: &'a str,
    /// Tried in this order until one has a feed for us ([`crate::feed_addresses`]).
    pub feeds: &'a [String],
    /// This machine's random id. It decides its place in a rollout and is never sent.
    pub machine: &'a str,
    /// The person's setting, `None` while they have not touched it.
    pub automatic: Option<bool>,
    pub network: &'a Network,
    pub clock: &'a dyn Clock,
    pub try_out: &'a TryOut,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The new program is in place. Whoever is still running is the old one.
    Updated { to: Version },
    /// There was nothing to take: why not.
    Nothing(Choice),
    /// Not ours to replace, or nobody asked and it does not update by itself.
    NotAllowed(Origin),
}

impl Updater<'_> {
    /// What [`Self::run`] would take now, without taking it.
    pub fn look(&self, asked: Asked) -> Result<Choice, UpdateError> {
        let _lock = self.lock()?;
        self.choose(asked)
    }

    pub fn run(&self, asked: Asked) -> Result<Outcome, UpdateError> {
        let origin = Origin::of(self.program.path(), self.receipt);
        if !origin.may_update(asked, self.automatic) {
            return Ok(Outcome::NotAllowed(origin));
        }
        let _lock = self.lock()?;
        let (version, build) = match self.choose(asked)? {
            Choice::Take { version, build } => (version, build),
            nothing => return Ok(Outcome::Nothing(nothing)),
        };
        let installer = Installer {
            network: self.network,
            clock: self.clock,
            try_out: self.try_out,
        };
        installer.install(self.program, version, &build)?;
        Ok(Outcome::Updated { to: version })
    }

    fn choose(&self, asked: Asked) -> Result<Choice, UpdateError> {
        let feed = self.feed()?;
        let now = self.clock.now();
        let target = target();
        Ok(choose(
            &feed,
            self.running,
            &target,
            self.machine,
            now,
            asked,
        ))
    }

    /// The first address with a feed we can use. If none has, the first one's reason:
    /// it is the one that should have worked.
    fn feed(&self) -> Result<Feed, UpdateError> {
        let mut first_error = None;
        for address in self.feeds {
            match self.network.feed(address).and_then(|file| self.read(&file)) {
                Ok(feed) => return Ok(feed),
                Err(error) => first_error = first_error.or(Some(error)),
            }
        }
        Err(first_error.unwrap_or(UpdateError::FeedUnreadable))
    }

    fn read(&self, file: &[u8]) -> Result<Feed, UpdateError> {
        let feed = Feed::read(open(file, self.keys).ok_or(UpdateError::FeedNotOurs)?)?;
        if feed.channel != self.channel {
            return Err(UpdateError::FeedOfAnotherChannel);
        }
        if feed.expires <= self.clock.now() {
            return Err(UpdateError::FeedExpired);
        }
        self.remember(feed.issued)?;
        Ok(feed)
    }

    /// Without this an old signed feed, with a hole in the version it offers or none of
    /// the newer ones, could be shown to a machine until it expires.
    fn remember(&self, issued: UtcMs) -> Result<(), UpdateError> {
        let path = self.data.join(SEEN);
        let mut seen: BTreeMap<String, UtcMs> = fs::read(&path)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let newest = seen.get(self.channel).copied();
        if newest.is_some_and(|newest| issued < newest) {
            return Err(UpdateError::FeedOlder);
        }
        if newest == Some(issued) {
            return Ok(());
        }
        seen.insert(self.channel.to_owned(), issued);
        let text = serde_json::to_vec(&seen).unwrap_or_default();
        let new = path.with_extension("new");
        write_for_owner(&new, &text)
            .and_then(|()| fs::rename(&new, &path))
            .map_err(UpdateError::disk("writing in Pacer's data folder"))
    }

    /// Saves a second download. It is not what keeps two updates apart: each has its own
    /// file until the last step, so a disk that cannot lock is no reason to stop.
    fn lock(&self) -> Result<Lock, UpdateError> {
        let failed = UpdateError::disk("writing in Pacer's data folder");
        fs::create_dir_all(self.data).map_err(&failed)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(self.data.join(LOCK))
            .map_err(&failed)?;
        // One that an older version made wider is narrowed.
        let _ = lock.set_permissions(fs::Permissions::from_mode(0o600));
        match lock.try_lock() {
            Err(TryLockError::WouldBlock) => Err(UpdateError::Busy),
            Ok(()) | Err(TryLockError::Error(_)) => Ok(Lock(lock)),
        }
    }
}

/// What is in Pacer's folder is for the person alone, whatever the umask says.
fn write_for_owner(path: &Path, text: &[u8]) -> io::Result<()> {
    let mut file = File::options()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(text)
}

struct Lock(File);

impl Drop for Lock {
    /// Unlocked and not just closed. A process that another thread is starting has a copy
    /// of every open file for a moment, and the lock would last as long: whoever looks for
    /// an update then would be told that another one is running.
    fn drop(&mut self) {
        let _ = self.0.unlock(); // closing it, which comes next, does the same
    }
}

#[cfg(test)]
mod tests;
