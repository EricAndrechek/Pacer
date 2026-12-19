//! An invented store of the Mac app, for tests only.

use std::fs;
use std::path::Path;

use crate::preferences;

/// `core/testdata/mac-store/store.sql`: 18 requests of two accounts, on three days.
const STORE: &str = include_str!("../../../testdata/mac-store/store.sql");

/// What the app kept beside it.
const PREFERENCES: &[u8] = include_bytes!("../../../testdata/mac-store/preferences.plist");

/// Makes the store at `path` with its preferences, and then does `also` to it.
pub fn make(path: &Path, also: &str) -> rusqlite::Result<()> {
    let db = rusqlite::Connection::open(path)?;
    db.execute_batch(STORE)?;
    db.execute_batch(also)?;
    let beside = path.with_file_name(preferences::PLACE);
    let made = beside.parent().map_or(Ok(()), fs::create_dir_all);
    made.and_then(|()| fs::write(beside, PREFERENCES))
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}
