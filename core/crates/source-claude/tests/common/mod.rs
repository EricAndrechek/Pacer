//! A machine with Claude Code on it: a home folder, its transcripts, a store.

// Each file of tests uses a part of this, and a helper that fails is a failed test.
#![allow(dead_code, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use pacer_domain::{Fact, FactKey, Record, Request, Tokens, WriterId};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{
    Batch, Cursor, Pass, SourceError, Stop, Store, UsageSource, Views, Why, WriterRole,
};
use pacer_source_claude::{Places, Transcripts};

pub struct Machine {
    pub home: PathBuf,
    pub source: Transcripts,
    pub store: MemoryStore,
}

impl Machine {
    pub fn new() -> Self {
        Self::reading(|source| source)
    }

    /// One whose transcripts are read by several at once, however little is in them.
    #[allow(dead_code)]
    pub fn with_readers() -> Self {
        Self::reading(|source| source.readers(4))
    }

    fn reading(how: impl FnOnce(Transcripts) -> Transcripts) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-source-claude-tests-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let home = std::env::temp_dir().join(name);
        fs::create_dir_all(&home).unwrap();
        let home = fs::canonicalize(home).unwrap();
        let places = Places {
            home: home.clone(),
            apps: Some(home.join("Library/Application Support")),
            ..Places::default()
        };
        Self {
            home,
            source: how(Transcripts::new(places, WriterId::new("w1"))),
            store: MemoryStore::default(),
        }
    }

    /// A transcript's place, such as `acme/s1.jsonl`. A whole path stays what it is.
    pub fn at(&self, transcript: &str) -> PathBuf {
        self.home.join(".claude/projects").join(transcript)
    }

    pub fn write(&self, transcript: &str, text: impl AsRef<[u8]>) {
        let path = self.at(transcript);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn append(&self, transcript: &str, text: impl AsRef<[u8]>) {
        let path = self.at(transcript);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::OpenOptions::new().append(true).create(true).open(path);
        file.unwrap().write_all(text.as_ref()).unwrap();
    }

    /// Reads everything new, or what is new in these transcripts, as the daemon
    /// does: what it said, and the batches it took.
    pub fn catch_up(&self, changed: Option<&[&str]>) -> (Pass, Vec<Batch>) {
        let (pass, batches) = self.catch_up_until(changed, usize::MAX);
        (pass.unwrap(), batches)
    }

    /// The same, for an engine that stops after so many batches.
    pub fn catch_up_until(
        &self,
        changed: Option<&[&str]>,
        most: usize,
    ) -> (Result<Pass, SourceError>, Vec<Batch>) {
        let changed: Option<Vec<_>> =
            changed.map(|paths| paths.iter().map(|path| self.at(path)).collect());
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        let known = ledger.checkpoints(&self.source.id(), changed.as_deref());
        let mut batches = Vec::new();
        let pass = self
            .source
            .catch_up(changed.as_deref(), &known.unwrap(), &mut |batch| {
                if batches.len() == most {
                    return Err(Stop);
                }
                batches.push(batch.clone());
                ledger.apply(batch, &FlatRules::default()).unwrap();
                Ok(())
            });
        (pass, batches)
    }

    /// Stores this, as if it had been read.
    pub fn keep(&self, batch: Batch) {
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
    }

    pub fn facts(&self) -> Vec<(FactKey, Fact)> {
        let (records, _) = self
            .store
            .records_after(Cursor::default(), usize::MAX)
            .unwrap();
        let facts = records.into_iter().filter_map(|record| match record {
            Record::Fact(fact) => Some((fact.key(), fact)),
            _ => None,
        });
        let mut facts: Vec<_> = facts.collect();
        facts.sort_by(|a, b| a.0.cmp(&b.0));
        facts
    }

    pub fn requests(&self) -> Vec<Request> {
        let facts = self.facts().into_iter();
        let requests = facts.filter_map(|(_, fact)| match fact {
            Fact::Request(request) => Some(request),
            _ => None,
        });
        requests.collect()
    }

    /// The ids of the requests, for a glance at which are there.
    pub fn ids(&self) -> Vec<String> {
        let requests = self.requests();
        let ids = requests.iter().map(|r| r.id.request().unwrap().to_owned());
        ids.collect()
    }

    /// What the store says is missing: why, whether its file is gone, and how many lines.
    pub fn missed(&self) -> Vec<(Why, bool, u64)> {
        let mut sums = BTreeMap::new();
        for missed in self.store.gaps().unwrap().value {
            *sums.entry((missed.gap.why, missed.gone)).or_default() += missed.gap.lines;
        }
        let sums = sums.into_iter();
        sums.map(|((why, gone), lines)| (why, gone, lines))
            .collect()
    }

    pub fn checkpoints(&self) -> usize {
        let ledger = self.store.writer(WriterRole::Daemon).unwrap();
        ledger.checkpoints(&self.source.id(), None).unwrap().len()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

/// Input, output, cache reads, and cache writes of five minutes and an hour.
pub fn sum<'a>(requests: impl IntoIterator<Item = &'a Request>) -> [u64; 5] {
    let mut sum = [0; 5];
    for request in requests {
        let Tokens {
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            ..
        } = request.tokens;
        let counts = [input, output, cache_read, cache_write_5m, cache_write_1h];
        for (sum, count) in sum.iter_mut().zip(counts) {
            *sum += count.unwrap_or(0);
        }
    }
    sum
}

/// One line of a streamed or a finished answer, with its line end.
pub fn answer(request: &str, time: &str, output: u64, finished: bool) -> String {
    let stop = if finished { r#""end_turn""# } else { "null" };
    format!(
        r#"{{"type":"assistant","timestamp":"2026-03-01T{time}Z","sessionId":"s1","cwd":"/work/acme","version":"2.1.0","requestId":"{request}","message":{{"id":"m-{request}","model":"model-a","stop_reason":{stop},"usage":{{"input_tokens":3,"output_tokens":{output},"cache_read_input_tokens":11,"cache_creation":{{"ephemeral_5m_input_tokens":13,"ephemeral_1h_input_tokens":17}}}}}}}}"#
    ) + "\n"
}
