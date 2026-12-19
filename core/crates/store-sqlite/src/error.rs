//! What SQLite or the system says becomes fixed text and a code: its own words can
//! quote a path or a value, and an error ends up in a log.

use pacer_ports::StoreError;
use rusqlite::ErrorCode;

/// An error inside this crate, before it is known what was being done.
#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Store(StoreError),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Something the store wrote itself cannot be understood.
pub const UNREADABLE: Error = Error::Store(StoreError::Corrupt("a stored value cannot be read"));

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        UNREADABLE
    }
}

impl Error {
    /// `what` was being done when this happened.
    pub fn during(self, what: &'static str) -> StoreError {
        match self {
            Self::Store(error) => error,
            Self::Sql(rusqlite::Error::SqliteFailure(failure, _)) => match failure.code {
                ErrorCode::DatabaseCorrupt => StoreError::Corrupt("SQLite found a damaged page"),
                ErrorCode::NotADatabase => StoreError::Corrupt("the file is not a database"),
                _ => StoreError::Failed {
                    what,
                    code: Some(failure.extended_code.get()),
                },
            },
            Self::Sql(
                rusqlite::Error::InvalidColumnType(..)
                | rusqlite::Error::FromSqlConversionFailure(..)
                | rusqlite::Error::IntegralValueOutOfRange(..),
            ) => StoreError::Corrupt("a stored value cannot be read"),
            Self::Sql(rusqlite::Error::QueryReturnedNoRows) => {
                StoreError::Corrupt("something a stored fact refers to is missing")
            }
            Self::Sql(_) => StoreError::Failed { what, code: None },
        }
    }
}

/// For an error of the system, whose text names the file.
pub fn io(what: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |error| StoreError::Failed {
        what,
        code: error.raw_os_error(),
    }
}
