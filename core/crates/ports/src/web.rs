//! Asking a server something. One implementation speaks HTTPS; the tests have another, so
//! that days of asking take no time and reach nobody.

use std::fmt;
use std::time::Duration;

use crate::Secret;

pub struct Question<'a> {
    pub url: &'a str,
    /// Goes to the server that `url` names and to no other, wherever that points to.
    pub token: Option<&'a Secret>,
    pub headers: &'a [(&'a str, &'a str)],
    /// An answer with more bytes than this is none.
    pub longest: u64,
    /// For all of it. A server that sends a byte now and then does not keep us longer.
    pub patience: Duration,
}

/// What a server said, whether it liked the question or not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        let is_it = |header: &&(String, String)| header.0.eq_ignore_ascii_case(name);
        let found = self.headers.iter().find(is_it);
        found.map(|(_, value)| value.as_str())
    }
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

impl fmt::Display for NetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => f.write_str("no connection"),
            Self::TooSlow => f.write_str("too slow"),
            Self::NotSecure => f.write_str("no secure connection"),
            Self::Status(status) => write!(f, "HTTP {status}"),
            Self::WrongSize => f.write_str("the connection broke off, or sent more than it said"),
        }
    }
}

impl std::error::Error for NetworkError {}

pub trait Web: Send + Sync {
    /// One request, never tried again: how often to ask is for whoever asks to say.
    /// [`NetworkError::Status`] is not among the errors. That is an answer.
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError>;
}

/// Something brought to a server, where [`Question`] is something asked of one.
pub struct Letter<'a> {
    /// Nobody is followed who says to bring it somewhere else.
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    pub patience: Duration,
}

/// Apart from [`Web`], so that who is given that can ask and not tell.
pub trait Post: Send + Sync {
    /// Once, never tried again. A status that says no is an answer, as with [`Web::ask`].
    fn post(&self, letter: &Letter<'_>) -> Result<Reply, NetworkError>;
}
