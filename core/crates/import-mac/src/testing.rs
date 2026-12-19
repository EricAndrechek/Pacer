//! An invented store of the Mac app, for tests only.

use std::path::Path;

/// `core/testdata/mac-store/store.sql`: 17 requests of two accounts, on three days.
const STORE: &str = include_str!("../../../testdata/mac-store/store.sql");

/// Makes the store at `path`, and then does `also` to it.
pub fn make(path: &Path, also: &str) -> rusqlite::Result<()> {
    let db = rusqlite::Connection::open(path)?;
    db.execute_batch(STORE)?;
    db.execute_batch(also)
}
