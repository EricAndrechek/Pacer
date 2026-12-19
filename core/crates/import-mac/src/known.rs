//! Which requests are here from transcripts.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use pacer_domain::{Fact, Record, Request, SessionId, TRANSCRIPT};
use pacer_ports::{Cursor, Store};

use crate::error::Result;

/// Records read at once. Few, as macOS keeps more than a hundred of the larger pieces of
/// memory that a program gave back, and counts them as the program's.
const PAGE: usize = 1_000;

/// Millions of requests as a number each. Two with one number would leave a row out that
/// is needed, once in some millions of imports, and the check would find it.
#[derive(Default)]
pub struct Known {
    requests: HashSet<u64>,
    sessions: HashSet<SessionId>,
}

impl Known {
    pub fn read(store: &dyn Store) -> Result<Self> {
        let mut known = Self::default();
        every_fact(store, |fact| {
            if let Fact::Request(request) = fact {
                known.add(&request);
            }
        })?;
        Ok(known)
    }

    pub fn add(&mut self, request: &Request) {
        if request.source.as_str() != TRANSCRIPT {
            return;
        }
        // One that is not finished can still learn of more output.
        let output = (!request.finished).then_some(request.tokens.output.unwrap_or(0));
        self.requests.insert(number(request, output));
        for session in request.session.iter().chain(&request.other_sessions) {
            if !self.sessions.contains(session) {
                self.sessions.insert(session.clone());
            }
        }
    }

    /// Whether a transcript has said all that `request` says of what was used.
    pub fn has(&self, request: &Request) -> bool {
        let output = Some(request.tokens.output.unwrap_or(0));
        let has = |output| self.requests.contains(&number(request, output));
        has(None) || has(output)
    }

    pub fn has_session(&self, session: &SessionId) -> bool {
        self.sessions.contains(session)
    }
}

/// What tells a request from every other, whoever read it. With `output` only for a copy
/// that is not finished.
pub fn number(request: &Request, output: Option<u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    name(request).hash(&mut hasher);
    output.hash(&mut hasher);
    hasher.finish()
}

/// What two copies of one request have in common, whoever read them.
fn name(request: &Request) -> (Option<&str>, Option<&str>, Option<u32>) {
    let id = &request.id;
    (id.request(), id.message().or(id.stand_in()), id.index())
}

/// Everything in the store, with every copy of it. Only a few thousand at a time are in
/// memory.
pub fn every_fact(store: &dyn Store, mut each: impl FnMut(Fact)) -> Result<()> {
    let mut cursor = Cursor::default();
    loop {
        let (records, next) = store.records_after(cursor, PAGE)?;
        if records.is_empty() {
            return Ok(());
        }
        for record in records {
            if let Record::Fact(fact) = record {
                each(fact);
            }
        }
        cursor = next;
    }
}
