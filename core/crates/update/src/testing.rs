use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use pacer_domain::UtcMs;

use crate::{Build, FORMAT, Feed, Release, Sha256, target};

/// A folder of the test's own, gone with it.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("pacer-update-tests-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(fs::canonicalize(path).unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub const NOW: UtcMs = UtcMs(1_800_000_000_000);
pub const HOUR: i64 = 60 * 60 * 1000;

/// A release for this machine, published an hour ago.
pub fn release(version: &str, url: &str, program: &[u8]) -> Release {
    let build = Build {
        url: url.into(),
        size: program.len() as u64,
        sha256: Sha256::of(program),
    };
    Release {
        version: version.parse().unwrap(),
        published: UtcMs(NOW.0 - HOUR),
        rollout_hours: 0,
        minimum: None,
        pulled: false,
        builds: BTreeMap::from([(target(), build)]),
    }
}

pub fn feed(releases: Vec<Release>) -> Feed {
    Feed {
        format: FORMAT,
        channel: "stable".into(),
        issued: UtcMs(NOW.0 - HOUR),
        expires: UtcMs(NOW.0 + 90 * 24 * HOUR),
        releases,
    }
}
