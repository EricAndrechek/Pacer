//! Files that are whole or as they were, and for this person alone.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// In one step, so that nobody reads half of one and no end at the wrong moment leaves one.
/// Whoever calls it makes sure that nobody else writes the same file now.
pub fn write_whole(path: &Path, text: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut options = OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (|| {
        let mut file = options.open(&new)?;
        file.write_all(text)?;
        // Or a power cut could leave the new name with nothing in it.
        file.sync_all()?;
        fs::rename(&new, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}
