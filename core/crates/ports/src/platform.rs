//! What the operating system does for Pacer. Small separate interfaces, so that
//! whoever needs the time is not handed the credentials too.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use pacer_domain::settings::SettingName;
use pacer_domain::{LoginId, MachineObservation, ProviderId, UtcMs, WriterId};
use zeroize::Zeroize;

use crate::failed;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformError {
    /// This system has no such thing, or it is locked or switched off.
    Unavailable(&'static str),
    /// The person or the system said no.
    Denied,
    /// It had its time and was ended. Nobody said anything.
    TooSlow,
    /// Anything else. `what` was being done, and the code the system or a library
    /// gave for it.
    Failed {
        what: &'static str,
        code: Option<i32>,
    },
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "unavailable: {why}"),
            Self::Denied => f.write_str("not permitted"),
            Self::TooSlow => f.write_str("it took too long"),
            Self::Failed { what, code } => failed(f, what, *code),
        }
    }
}

impl std::error::Error for PlatformError {}

pub trait Clock: Send + Sync {
    fn now(&self) -> UtcMs;
    fn sleep(&self, time: Duration);
}

/// The computer Pacer runs on.
pub trait Host: Send + Sync {
    /// What it is like now, but for the store's file, which only the store knows. Says
    /// nothing that names the hardware, not even hashed, and nothing that another process
    /// of this person would say differently. Takes well below a millisecond.
    fn look(&self, writer: &WriterId, at: UtcMs) -> MachineObservation;
}

/// A token or password. It can be used and not much else: it has no text form,
/// cannot be copied and cannot be written into a record, so it cannot reach a
/// log, a fact or a message by accident. Its bytes are overwritten with zeros when
/// it is dropped, so the memory it leaves does not hold it.
///
/// ```
/// assert_eq!(pacer_ports::Secret::new("x".into()).expose(), "x");
/// ```
/// ```compile_fail
/// println!("{:?}", pacer_ports::Secret::new("x".into()));
/// ```
/// ```compile_fail
/// println!("{}", pacer_ports::Secret::new("x".into()));
/// ```
/// ```compile_fail
/// let copy = pacer_ports::Secret::new("x".into()).clone();
/// ```
/// ```compile_fail
/// serde_json::to_string(&pacer_ports::Secret::new("x".into()));
/// ```
pub struct Secret(Box<str>);

impl Secret {
    pub fn new(mut secret: String) -> Self {
        // A box is as long as what is in it: one made from a longer buffer would be moved
        // there, and leave the bytes where they were. So they are copied, and wiped there.
        if secret.len() == secret.capacity() {
            return Self(secret.into_boxed_str());
        }
        let exact = Box::from(secret.as_str());
        secret.zeroize();
        Self(exact)
    }

    /// For the one call that sends it where it belongs.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Names a login without holding it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CredentialRef {
    pub provider: ProviderId,
    /// `None` is the machine's ordinary login.
    pub login: Option<LoginId>,
}

/// Reads logins an agent has made. Never refreshes or changes one.
pub trait CredentialReader: Send + Sync {
    fn list(&self, provider: &ProviderId) -> Result<Vec<CredentialRef>, PlatformError>;
    fn read(&self, which: &CredentialRef) -> Result<Secret, PlatformError>;
}

/// A secret that some program put into a keychain: what it is called, and nothing of what
/// is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainItem {
    pub service: String,
    /// `None` is the first one there is for the service, whoever it is for.
    pub account: Option<String>,
    /// To the second: what is written twice in one has the same date.
    pub written: UtcMs,
}

/// Where the system keeps what programs must not leave in a file, as on a Mac. Only read.
///
/// A keychain can ask the person at the screen before it gives something away. So whoever
/// was refused once must not come again by itself, and whoever got no answer not for ever: a
/// dialog that nobody saw looks like a computer that is busy.
pub trait Keychain: Send + Sync {
    /// The file that changes when an item does, and at other times too. To look at it costs
    /// nothing, so it can be done often.
    fn file(&self) -> &Path;

    /// The item for this service: the one of whoever runs this, else any. `None` if there is
    /// none. Nobody is asked for leave for this.
    fn find(&self, service: &str) -> Result<Option<KeychainItem>, PlatformError>;

    /// What is in it. `None` if it is gone. [`PlatformError::Unavailable`] while the keychain
    /// is locked and nobody can be asked to open it, which can be another time. Only
    /// [`PlatformError::Denied`] is a no.
    fn read(&self, item: &KeychainItem) -> Result<Option<Secret>, PlatformError>;
}

/// Where Pacer keeps the tokens that it holds itself, all of them in one text: in a Mac's
/// keychain, under an item of its own, else in a file that is for its owner alone. Never where
/// settings are: a person may keep those in a repository.
pub trait Vault: Send + Sync {
    /// What it holds, or `None` where it holds nothing yet. Never asks anybody: where the
    /// system would have to, this is [`PlatformError::Denied`].
    fn open(&self) -> Result<Option<Secret>, PlatformError>;

    /// Puts `text` in the place of what it holds.
    fn keep(&self, text: &Secret) -> Result<(), PlatformError>;

    /// Where that is, as a person reads it: `the keychain`, or a file.
    fn place(&self) -> String;

    /// Deletes what it holds, as Pacer is taken away. Nothing where it holds nothing. Never
    /// asks anybody either.
    fn forget(&self) -> Result<(), PlatformError>;

    /// What an earlier Pacer kept, each in the form it wrote, where that can be read without
    /// asking anybody. Only asked for while this holds nothing.
    fn earlier(&self) -> Vec<Secret> {
        vec![]
    }

    /// The key to Claude Desktop's logins that an earlier Pacer kept, where that can be read
    /// without asking anybody. Only to open them with, at once: it is never kept.
    fn earlier_desktop_key(&self) -> Option<Secret> {
        None
    }
}

/// Another program on this computer, asked a short question: one that a tool installed, that
/// answers in a moment and asks nobody anything.
pub trait Programs: Send + Sync {
    /// Where the program `name` is: in a folder of `PATH`, else the first of `also` that is
    /// one. `None` where it is in neither.
    fn find(&self, name: &str, also: &[PathBuf]) -> Option<PathBuf>;

    /// What `program` printed when it was run with `words`: with nothing to read, at a low
    /// priority, and with no environment but `environment` and a `PATH` of its own folder and
    /// the system's. What it says on its other output is not read. More than `longest` bytes is
    /// [`PlatformError::Failed`], as is any ending but a good one; [`PlatformError::TooSlow`]
    /// once it was ended after `limit`.
    fn ask(
        &self,
        program: &Path,
        words: &[&str],
        environment: &[(&str, &OsStr)],
        limit: Duration,
        longest: usize,
    ) -> Result<String, PlatformError>;
}

/// Whether the system shows what Pacer has to tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Granted,
    Denied,
    /// The system wants to ask the person first, and nobody had it do that.
    NotAsked,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notice {
    /// A notice with the same id replaces this one.
    pub id: String,
    pub title: String,
    pub body: String,
    /// Good to know, and nothing to look up for: it makes no sound.
    pub is_quiet: bool,
    /// What its button sets that keeps its limit quiet until that is reset, for a notice that
    /// has one. It goes with the notice, as not only who posted it can be told of the press.
    pub mute: Option<(SettingName, UtcMs)>,
}

/// What a person did with a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// The notice itself, or the button for it: they want to see more.
    Open,
    Mute,
}

/// Told what was done with the notice of this id.
pub type OnPressed = Box<dyn Fn(Pressed, &str) + Send + Sync>;

/// [`PlatformError::Unavailable`] where no notice can be shown at all, such as without a
/// screen, or for a program that the system does not know as part of an app.
pub trait Notifier: Send + Sync {
    fn permission(&self) -> Result<Permission, PlatformError>;

    /// Has the system ask the person, unless it did already, and waits for what they say.
    /// Only somebody who is setting Pacer up expects that.
    fn ask(&self) -> Result<Permission, PlatformError>;

    fn post(&self, notice: &Notice) -> Result<(), PlatformError>;

    /// Nothing happens where it is not there any more.
    fn withdraw(&self, id: &str) -> Result<(), PlatformError>;

    /// Calls `pressed` from now on, also for notices from before this program began where the
    /// system tells of those. On a thread of the system's, which must not be kept waiting.
    fn listen(&self, pressed: OnPressed);
}

/// An error is the last thing it is told: nothing is watched from then on.
pub type OnChange = Box<dyn Fn(Result<&[PathBuf], PlatformError>) + Send + Sync>;

pub trait Watcher: Send + Sync {
    /// Calls `changed` with paths that were created, written or removed under
    /// `roots`, until the guard is dropped. A folder among them stands for all that
    /// is in it. A hint, not a record: changes may be joined together or missed, so
    /// a slow regular pass is still needed.
    ///
    /// [`PlatformError::Unavailable`] where the system would say nothing, such as of
    /// what another computer does on a shared drive, or will not watch this much.
    fn watch(&self, roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError>;
}

/// Ends the watching when dropped.
pub struct WatchGuard(Option<Box<dyn FnOnce() + Send>>);

impl WatchGuard {
    pub fn new(end: impl FnOnce() + Send + 'static) -> Self {
        Self(Some(Box::new(end)))
    }
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(end) = self.0.take() {
            end();
        }
    }
}
