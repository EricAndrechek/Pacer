//! What the tests here share: a folder that is gone when the test ends, and what
//! one transcript's lines become.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use pacer_domain::{Fact, ProviderError, Request, SessionEvent, UtcMs, WriterId};
use pacer_ports::Why;

use super::checkpoint::SoFar;
use super::files::Part;
use super::reader::{Owners, Reader};

/// When every transcript here was last changed: 2026-12-01.
pub const WRITTEN: UtcMs = UtcMs(1_796_083_200_000);

/// What one transcript has beside its facts.
#[derive(Debug, Default, PartialEq)]
pub struct Beside {
    pub broken: u64,
    pub unknown: u64,
    pub uncounted: BTreeSet<String>,
    pub drift: BTreeSet<String>,
}

impl Beside {
    /// Whether nothing is missing in the facts.
    pub fn is_nothing(&self) -> bool {
        (self.broken, self.unknown, self.uncounted.len()) == (0, 0, 0)
    }
}

/// What the lines of one transcript say, in order.
pub fn read(part: &Part, lines: &[&str]) -> (Vec<Fact>, Beside) {
    let writer = WriterId::new("w1");
    let mut reader = Reader::new(&writer, part, Owners::default(), WRITTEN, SoFar::default());
    for line in lines {
        reader.line(line.as_bytes());
    }
    let mut beside = Beside::default();
    for gap in reader.so_far.gaps.of("").gaps {
        match gap.why {
            Why::Broken | Why::Unfinished => beside.broken += gap.lines,
            Why::Unknown => beside.unknown += gap.lines,
            Why::Uncounted(name) => drop(beside.uncounted.insert(name)),
        }
    }
    let facts = std::mem::take(&mut reader.facts);
    beside.drift = reader.pass().drift;
    (facts, beside)
}

pub fn requests(facts: &[Fact]) -> Vec<&Request> {
    let mut found = Vec::new();
    for fact in facts {
        if let Fact::Request(request) = fact {
            found.push(request);
        }
    }
    found
}

pub fn errors(facts: &[Fact]) -> Vec<&ProviderError> {
    let mut found = Vec::new();
    for fact in facts {
        if let Fact::Error(error) = fact {
            found.push(error);
        }
    }
    found
}

pub fn events(facts: &[Fact]) -> Vec<&SessionEvent> {
    let mut found = Vec::new();
    for fact in facts {
        if let Fact::Session(event) = fact {
            found.push(event);
        }
    }
    found
}

pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-source-claude-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        // The system's folder for temporary files can itself be a link.
        Self(fs::canonicalize(path).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn folder(&self, inside: &str) -> PathBuf {
        let path = self.0.join(inside);
        fs::create_dir_all(&path).unwrap();
        path
    }

    pub fn file(&self, inside: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(inside);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[cfg(unix)]
    pub fn link(&self, to: &str, at: &str) {
        std::os::unix::fs::symlink(self.0.join(to), self.0.join(at)).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
