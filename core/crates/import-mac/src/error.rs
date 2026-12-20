//! Why something was not done. Never with a word of the file in it: it can hold anything.

use std::{fmt, io};

use pacer_ports::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The store that is filled.
    Store(StoreError),
    /// The old one could not be opened or read. SQLite's code for it, if it gave one.
    Old {
        what: &'static str,
        code: Option<i32>,
    },
    /// It is a database, and not one of the Mac app's.
    NotTheApps,
    /// Nothing can be made of it without this.
    Lacks(&'static str),
    /// The token of the local API could not be written.
    Token(io::ErrorKind),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::Old { what, code: None } => write!(f, "{what} failed"),
            Self::Old {
                what,
                code: Some(code),
            } => write!(f, "{what} failed (SQLite {code})"),
            Self::NotTheApps => f.write_str("the file is not a store of the Mac app"),
            Self::Lacks(what) => write!(f, "the file has no {what}"),
            Self::Token(why) => write!(f, "the token of the local API cannot be written ({why})"),
        }
    }
}

impl std::error::Error for Error {}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let code = error.sqlite_error().map(|error| error.extended_code.get());
        Self::Old {
            what: "reading the old store",
            code,
        }
    }
}
