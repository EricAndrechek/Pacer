//! Which requests are here from transcripts.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use pacer_domain::{Fact, Record, Request, SessionId, TRANSCRIPT};
use pacer_ports::{Cursor, Revision, Store};

use crate::error::Result;
use crate::share;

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

/// What a transcript has said of what a request used.
#[derive(Clone, Copy, Hash)]
enum Said {
    /// All of it.
    End,
    /// So much output until then. It can still learn of more.
    SoFar(u64),
    /// Nothing but zeros, be it finished or not: a session that was forked begins with such
    /// copies of what was said before. That is no news of one that the app has tokens for.
    Nothing,
}

impl Said {
    fn by(request: &Request) -> Self {
        match request.tokens.output {
            _ if request.tokens.is_only_zeros() => Self::Nothing,
            _ if request.finished => Self::End,
            output => Self::SoFar(output.unwrap_or(0)),
        }
    }
}

impl Known {
    /// `how_far` is told now and then, from 0 to 1.
    pub fn read(store: &dyn Store, how_far: &mut dyn FnMut(f64)) -> Result<Self> {
        let mut known = Self::default();
        every_fact(store, how_far, |fact| {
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
        self.requests.insert(hash(request, Said::by(request)));
        for session in request.session.iter().chain(&request.other_sessions) {
            if !self.sessions.contains(session) {
                self.sessions.insert(session.clone());
            }
        }
    }

    /// Whether a transcript has said all that `request` says of what was used.
    pub fn has(&self, request: &Request) -> bool {
        // Nothing from the old store is finished.
        let all = [Said::End, Said::by(request)];
        all.map(|said| hash(request, said))
            .iter()
            .any(|it| self.requests.contains(it))
    }

    pub fn has_session(&self, session: &SessionId) -> bool {
        self.sessions.contains(session)
    }
}

/// What tells a request from every other, whoever read it.
pub fn number(request: &Request) -> u64 {
    hash(request, ())
}

fn hash(request: &Request, also: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    name(request).hash(&mut hasher);
    also.hash(&mut hasher);
    hasher.finish()
}

/// What two copies of one request have in common, whoever read them.
fn name(request: &Request) -> (Option<&str>, Option<&str>, Option<u32>) {
    let id = &request.id;
    (id.request(), id.message().or(id.stand_in()), id.index())
}

/// Everything in the store, with every copy of it. Only a few thousand at a time are in
/// memory. `how_far` hears after each of those what share of it that was, or about that: a place
/// in the store's order is a number of changes, and so is its revision.
pub fn every_fact(
    store: &dyn Store,
    how_far: &mut dyn FnMut(f64),
    mut each: impl FnMut(Fact),
) -> Result<()> {
    let Revision(end) = store.revision()?;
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
        how_far(share(next.0, end));
    }
}
