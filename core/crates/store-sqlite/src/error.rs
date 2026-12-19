//! What SQLite or the system says becomes fixed text and a code: its own words can
//! quote a path or a value, and an error ends up in a log.

use std::io::ErrorKind;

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
                ErrorCode::DiskFull => StoreError::Full,
                ErrorCode::ReadOnly => StoreError::ReadOnly,
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => StoreError::Locked,
                _ if failure.extended_code.get() == NO_ROOM_TO_SHARE => StoreError::Full,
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

/// SQLITE_IOERR_SHMSIZE: the file that readers and the writer share could not be made
/// longer. SQLite says `DiskFull` for every other file, and for this one only this.
const NO_ROOM_TO_SHARE: i32 = 4874;

/// For an error of the system, whose text names the file.
pub fn io(what: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |error| match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => StoreError::Full,
        ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied => StoreError::ReadOnly,
        _ => StoreError::Failed {
            what,
            code: error.raw_os_error(),
        },
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::ffi;

    use super::*;

    #[test]
    fn what_somebody_can_do_something_about_has_a_name() {
        let sqlite = |code: i32| {
            let failure = rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
            Error::from(failure).during("storing a batch")
        };
        assert_eq!(sqlite(ffi::SQLITE_FULL), StoreError::Full);
        assert_eq!(sqlite(ffi::SQLITE_IOERR_SHMSIZE), StoreError::Full);
        assert_eq!(sqlite(ffi::SQLITE_READONLY_DIRECTORY), StoreError::ReadOnly);
        assert_eq!(sqlite(ffi::SQLITE_BUSY_SNAPSHOT), StoreError::Locked);
        assert!(matches!(
            sqlite(ffi::SQLITE_CORRUPT_VTAB),
            StoreError::Corrupt(_)
        ));
        let other = sqlite(ffi::SQLITE_IOERR_READ);
        assert_eq!(other.to_string(), "storing a batch failed (code 266)");

        let system = |kind: ErrorKind| io("making the store")(kind.into());
        assert_eq!(system(ErrorKind::QuotaExceeded), StoreError::Full);
        assert_eq!(system(ErrorKind::PermissionDenied), StoreError::ReadOnly);
        assert_eq!(StoreError::Full.to_string(), "the disk is full");
    }
}
