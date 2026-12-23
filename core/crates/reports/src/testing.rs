//! Things that tests need more than once.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pacer_domain::{Cost, Day, MachineObservation, NanoUsd, Tally, Usage, UtcMs};
use serde_json::json;

use crate::crash::{Crash, Place};
use crate::daily::{Daily, Model, OfModel, Parts};
use crate::feedback::Feedback;
use crate::machine::Machine;
use crate::problem::{Noticed, Problem};
use crate::words::{Command, Function, Installed, Plan, Source, Thread, Verdict, Version, Wrong};

/// Deleted at the end.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("pacer-reports-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn a_version() -> Version {
    Version::read("0.1.0").unwrap()
}

pub fn a_machine() -> Machine {
    let seen = json!({
        "writer": "acme-laptop",
        "provider": "pacer",
        "at": 0,
        "name": "acme-laptop",
        "os": "debian 13",
        "arch": "arm64",
        "kind": "linux",
    });
    let seen: MachineObservation = serde_json::from_value(seen).unwrap();
    Machine::of(&seen, "glibc", Some(true))
}

pub fn a_crash() -> Crash {
    let function = |name| Function::read(name).unwrap();
    Crash {
        at: UtcMs(1_798_160_523_004),
        version: a_version(),
        command: Command::of("daemon"),
        thread: Thread::of("main"),
        wrong: Wrong::read("index out of bounds: the len is 3 but the index is 7"),
        place: Place::of("crates/daemon/src/follow.rs", 123),
        stack: vec![
            function("pacer_daemon::follow::follow"),
            function("pacer::main"),
        ],
        after: 120,
    }
}

pub fn a_problem() -> Noticed {
    let failed = pacer_ports::StoreError::Failed {
        what: "opening the store",
        code: Some(14),
    };
    Noticed {
        at: UtcMs(1_798_160_523_004),
        version: a_version(),
        problem: Problem::from(&failed),
    }
}

pub fn a_feedback() -> Feedback {
    let text = format!(
        "pacer gate said GO in /home/alice/acme. {}",
        "Why? ".repeat(60)
    );
    let now = (UtcMs(1_798_160_523_004), a_version());
    Feedback::new(now, &text, Some(Verdict::of("go")), "/home/alice").unwrap()
}

pub fn usage(requests: u64) -> Usage {
    let mut usage = Usage {
        requests,
        cost: Cost {
            input: NanoUsd(250_000_000 * requests as i64),
            ..Cost::default()
        },
        ..Usage::default()
    };
    usage.tokens.input = Tally::from(Some(1_000 * requests));
    usage
}

pub fn a_daily() -> Daily {
    Daily {
        day: Day(20_805),
        installed: Installed::of("script"),
        parts: Parts {
            service: true,
            readings_plugin: true,
            crash_reports: true,
            ..Parts::default()
        },
        plans: [Plan::of("Ultra")].into(),
        sources: [Source::of("plugin"), Source::of("usage-endpoint")].into(),
        accounts: 1,
        sessions: 14,
        projects: 3,
        unpriced_models: 1,
        store_mb: 100,
        models: vec![
            OfModel {
                model: Model::named("claude-opus-5-5"),
                usage: usage(3),
            },
            OfModel {
                model: Model::named("other"),
                usage: usage(2),
            },
        ],
    }
}
