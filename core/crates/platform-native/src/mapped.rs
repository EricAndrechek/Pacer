//! A file's bytes where they lie: mapped into memory, read-only, so that a network's weights
//! are pages of their file, which the system reads in as they are used and drops again under
//! pressure, and not a copy that it has to keep. The one `unsafe` that reading weights takes
//! is here; `pacer-forecast-nets` reads the bytes.
//!
//! **Only for files that are replaced whole and never written in place,** as the weights are:
//! a new file is written beside the old one and renamed over it, and a mapping goes on
//! showing the file it was made of. A file changed in place while it is mapped would change
//! bytes that were promised not to change, and one cut short would end the process.

use std::fs::File;
use std::io;
use std::ops::Deref;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr::{self, NonNull};

/// A file's bytes, mapped read-only for as long as this lives.
pub struct MappedFile {
    start: NonNull<u8>,
    len: usize,
}

// SAFETY: the mapping is read-only and owned by this value alone; any thread may read it, and
// it is unmapped once, when the value is dropped.
unsafe impl Send for MappedFile {}
// SAFETY: as above: nothing changes the bytes, so reading them from many threads is fine.
unsafe impl Sync for MappedFile {}

impl MappedFile {
    /// The file at `path`, mapped. An empty file is an empty slice, with no mapping.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let len = usize::try_from(metadata.len())
            .map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge))?;
        if len == 0 {
            return Ok(Self {
                start: NonNull::dangling(),
                len: 0,
            });
        }
        // SAFETY: a new read-only, private mapping of `len` bytes of an open file, at an address
        // the system picks: it touches no memory of ours. The descriptor may be closed after.
        let start = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(start) = NonNull::new(start.cast::<u8>()) else {
            return Err(io::Error::from(io::ErrorKind::AddrNotAvailable));
        };
        Ok(Self { start, len })
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `len` bytes from `start` stay mapped and readable until `self` is dropped, and
        // nothing writes them (the module's rule for what is mapped). An empty one is a
        // dangling, aligned pointer, which an empty slice may have.
        unsafe { std::slice::from_raw_parts(self.start.as_ptr(), self.len) }
    }
}

impl Deref for MappedFile {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes()
    }
}

impl std::fmt::Debug for MappedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MappedFile")
            .field("len", &self.len)
            .finish()
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        if self.len > 0 {
            // SAFETY: the mapping `open` made, unmapped once; no slice of it outlives `self`.
            unsafe {
                libc::munmap(self.start.as_ptr().cast(), self.len);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!(
                "pacer-mapped-{}-{}",
                process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = env::temp_dir().join(name);
            fs::create_dir_all(&path).expect("a folder");
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_is_read_where_it_lies() {
        let folder = Folder::new();
        let path = folder.0.join("weights");
        let bytes: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(&path, &bytes).expect("written");
        let mapped = MappedFile::open(&path).expect("mapped");
        assert_eq!(&*mapped, bytes.as_slice());
        // A page boundary falls inside it, and it is aligned for floats.
        assert_eq!(mapped.as_ptr().align_offset(4), 0);
        // Another thread reads it too.
        let len = std::thread::scope(|s| s.spawn(|| mapped.len()).join().expect("read"));
        assert_eq!(len, bytes.len());
    }

    #[test]
    fn a_file_replaced_whole_leaves_the_mapping_as_it_was() {
        let folder = Folder::new();
        let path = folder.0.join("weights");
        fs::write(&path, b"first").expect("written");
        let mapped = MappedFile::open(&path).expect("mapped");
        let next = folder.0.join("weights.next");
        fs::write(&next, b"second").expect("written");
        fs::rename(&next, &path).expect("renamed");
        assert_eq!(&*mapped, b"first");
        assert_eq!(&*MappedFile::open(&path).expect("mapped"), b"second");
    }

    #[test]
    fn an_empty_or_missing_file() {
        let folder = Folder::new();
        let path = folder.0.join("empty");
        fs::write(&path, b"").expect("written");
        assert!(MappedFile::open(&path).expect("mapped").is_empty());
        let missing = MappedFile::open(&folder.0.join("nowhere")).map(|_| ());
        assert_eq!(missing.map_err(|e| e.kind()), Err(io::ErrorKind::NotFound));
        // A folder is not a file to map.
        let folder_kind = MappedFile::open(&folder.0)
            .map(|_| ())
            .map_err(|e| e.kind());
        assert_eq!(folder_kind, Err(io::ErrorKind::InvalidInput));
    }
}
