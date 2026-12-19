use std::fmt;

use crate::Version;

/// Why there was no update. Whatever it says, the program on disk is the one that
/// was there before, whole.
///
/// As everywhere in Pacer, fixed text and a code: never another library's message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// `what` could not be fetched.
    Network {
        what: &'static str,
        why: NetworkError,
    },
    /// Not signed, changed since, or signed with keys this program does not know.
    FeedNotOurs,
    /// Signed by us and not what this version can read.
    FeedUnreadable,
    FeedTooNew,
    FeedOfAnotherChannel,
    /// This machine has seen a newer one.
    FeedOlder,
    /// Nobody has signed a new one for a long time, someone is showing us an old
    /// one, or this machine's clock is wrong.
    FeedExpired,
    /// The feed names another file than the one that came.
    BuildNotOurs,
    /// It does not start here, or calls itself something else than the feed does.
    BuildDoesNotRun {
        version: Version,
    },
    /// Another update is under way.
    Busy,
    /// The file this program was started from is gone or is another one now: it was
    /// updated already, and only has to be started again.
    AlreadyReplaced,
    /// Something on this machine.
    Disk {
        what: &'static str,
        code: Option<i32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkError {
    Unreachable,
    TooSlow,
    /// The certificate is not one this machine trusts, or there is no TLS.
    NotSecure,
    Status(u16),
    /// The connection ended early, or there was more than there should be.
    WrongSize,
}

#[cfg(feature = "self-update")]
impl UpdateError {
    pub(crate) fn disk(what: &'static str) -> impl Fn(std::io::Error) -> Self {
        move |error| Self::Disk {
            what,
            code: error.raw_os_error(),
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network { what, why } => write!(f, "downloading {what} failed: {why}"),
            Self::FeedNotOurs => f.write_str("the update feed is not signed by Pacer; ignored"),
            Self::FeedUnreadable => f.write_str("the update feed cannot be read"),
            Self::FeedTooNew => f.write_str(
                "the update feed is newer than this version can read; run the install script again",
            ),
            Self::FeedOfAnotherChannel => f.write_str("the update feed is for another channel"),
            Self::FeedOlder => {
                f.write_str("the update feed is older than one seen before; ignored")
            }
            Self::FeedExpired => {
                f.write_str("the update feed has expired, or this machine's clock is wrong")
            }
            Self::BuildNotOurs => f.write_str("the download is not the signed one; thrown away"),
            Self::BuildDoesNotRun { version } => {
                write!(f, "{version} does not run on this machine; thrown away")
            }
            Self::Busy => f.write_str("another update is running"),
            Self::AlreadyReplaced => {
                f.write_str("this program was updated already; start it again")
            }
            Self::Disk {
                what,
                code: Some(code),
            } => {
                // Those that a person can do something about.
                let why = match code {
                    1 | 13 => "not allowed, ",
                    28 => "the disk is full, ",
                    30 => "it can only be read, ",
                    _ => "",
                };
                write!(f, "{what} failed ({why}code {code})")
            }
            Self::Disk { what, code: None } => write!(f, "{what} failed"),
        }
    }
}

impl std::error::Error for UpdateError {}

impl fmt::Display for NetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => f.write_str("no connection"),
            Self::TooSlow => f.write_str("too slow"),
            Self::NotSecure => f.write_str("no secure connection"),
            Self::Status(status) => write!(f, "HTTP {status}"),
            Self::WrongSize => f.write_str("wrong size"),
        }
    }
}
