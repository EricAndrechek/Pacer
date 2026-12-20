//! All of it into a store, from where the last run stopped.

use std::collections::BTreeMap;
use std::ops::AddAssign;

use pacer_domain::{Fact, SourceId, UtcMs};
use pacer_ports::{Batch, ChangeSet, Checkpoint, Deriver, Ledger, Store};

use crate::SOURCE;
use crate::corrected::corrections;
use crate::error::Result;
use crate::folders::folders;
use crate::known::Known;
use crate::logins::Links;
use crate::old::OldStore;
use crate::readings::{self, answers};
use crate::requests::{self, Taken, Transcripts, Why, samples};
use crate::set_up::TokenPlace;
use crate::share;

/// Facts stored at once. A run that is killed loses no more than these.
pub const AT_ONCE: usize = 5_000;

/// Where what is read goes.
pub struct Target<'a> {
    pub store: &'a dyn Store,
    pub ledger: &'a mut dyn Ledger,
    pub rules: &'a dyn Deriver,
    pub token: &'a dyn TokenPlace,
    pub read: Transcripts,
    pub now: UtcMs,
    pub at_once: usize,
}

/// What is being read, for whoever waits: each after the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Folders,
    Logins,
    Readings,
    /// Which requests are here already.
    Known,
    Requests,
}

/// What became of the rows of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Took {
    pub rows: u64,
    /// Facts that this store did not have.
    pub added: u64,
    /// Facts that it had, from an earlier run or because two rows say the same.
    pub there: u64,
}

impl AddAssign<&ChangeSet> for Took {
    fn add_assign(&mut self, changes: &ChangeSet) {
        self.added += changes.added as u64;
        self.there += (changes.improved + changes.unchanged) as u64;
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TakenIn {
    /// The last run did not come to its end, and this one began where it stopped.
    pub went_on: bool,
    pub folders: Took,
    pub folders_left: u64,
    pub links: Took,
    /// Logins that an earlier import had from the app, and that the app has taken back since.
    pub corrected: u64,
    pub readings: Took,
    pub requests: Took,
    /// Rows of requests that transcripts have told.
    pub known: u64,
    pub left: BTreeMap<Why, u64>,
}

/// How far the last run came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Readings(UtcMs),
    Requests(i64),
}

impl Place {
    fn read(state: &[u8]) -> Option<Self> {
        let (step, at) = str::from_utf8(state).ok()?.split_once(' ')?;
        let at = at.parse().ok()?;
        match step {
            "readings" => Some(Self::Readings(UtcMs(at))),
            "requests" => Some(Self::Requests(at)),
            _ => None,
        }
    }

    fn written(self) -> Vec<u8> {
        match self {
            Self::Readings(UtcMs(at)) => format!("readings {at}"),
            Self::Requests(row) => format!("requests {row}"),
        }
        .into_bytes()
    }
}

impl Target<'_> {
    /// Stores the facts together with how far that is, or with the end of it.
    fn store(
        &mut self,
        old: &OldStore,
        facts: Vec<Fact>,
        place: Option<Place>,
    ) -> Result<ChangeSet> {
        let checkpoint = Checkpoint {
            source: SourceId::new(SOURCE),
            item: old.id().to_owned(),
            state: place.map(Place::written),
        };
        let batch = Batch {
            facts,
            checkpoints: vec![checkpoint],
            only_copy: true,
            ..Batch::default()
        };
        Ok(self.ledger.apply(batch, self.rules)?)
    }

    fn last_place(&self, old: &OldStore) -> Result<Option<Place>> {
        let all = self.ledger.checkpoints(&SourceId::new(SOURCE), None)?;
        let mine = all.into_iter().find(|it| it.item == old.id());
        Ok(mine.and_then(|it| Place::read(&it.state?)))
    }
}

/// Takes in everything that the rules let through. The transcripts must have been read
/// before: what is known from them is not taken in again. What may be in one that was not is
/// left for a later call.
///
/// It may end at any point. The next call goes on from the last batch, and one after a call
/// that came to its end reads all of it again, which changes nothing that is not new.
/// `progress` is told after each batch what is read and what share of that was, from 0 to 1.
pub fn take_in(
    old: &OldStore,
    into: &mut Target,
    progress: &mut dyn FnMut(Step, f64),
) -> Result<TakenIn> {
    let writer = into.store.id().clone();
    let place = into.last_place(old)?;
    let mut taken = TakenIn {
        went_on: place.is_some(),
        ..TakenIn::default()
    };
    let since = match place {
        Some(Place::Readings(since)) => since,
        _ => UtcMs(i64::MIN),
    };
    let start = place.unwrap_or(Place::Readings(since));

    // Few, so these are always stored, also by a run that goes on.
    let found = folders(old, &writer)?;
    taken.folders_left = found.left;
    taken.folders.rows = found.looks.len() as u64 + found.left;
    let facts = found.looks.into_iter().map(Fact::from).collect();
    taken.folders += &into.store(old, facts, Some(start))?;
    progress(Step::Folders, 1.0);

    let links = Links::read(old, &writer)?;
    let facts = links.login.iter().chain(&links.sessions);
    let facts: Vec<_> = facts.cloned().map(Fact::from).collect();
    taken.links.rows = facts.len() as u64;
    taken.links += &into.store(old, facts, Some(start))?;
    // Beside these, so that one which comes by itself is not said twice.
    let wrong = corrections(&into.store.account_links()?.value, &links, &writer);
    taken.corrected = wrong.len() as u64;
    if !wrong.is_empty() {
        let facts = wrong.into_iter().map(Fact::from).collect();
        into.store(old, facts, Some(start))?;
    }
    progress(Step::Logins, 1.0);

    let after = match place {
        Some(Place::Requests(row)) => row,
        _ => {
            let of = readings::count(old)?;
            let mut facts = vec![];
            answers(old, since, &writer, |answer| {
                // A run that goes on begins with this moment, and stores again what was of it.
                if facts.len() >= into.at_once {
                    let place = Place::Readings(answer.at);
                    let stored = into.store(old, std::mem::take(&mut facts), Some(place))?;
                    taken.readings += &stored;
                    progress(Step::Readings, share(taken.readings.rows, of));
                }
                taken.readings.rows += answer.rows;
                facts.extend(answer.readings.into_iter().map(Fact::from));
                Ok(true)
            })?;
            let first = Some(Place::Requests(i64::MIN));
            taken.readings += &into.store(old, facts, first)?;
            progress(Step::Readings, 1.0);
            i64::MIN
        }
    };

    let known = Known::read(into.store, &mut |share| progress(Step::Known, share))?;
    let of = requests::count(old, after)?;
    let (mut facts, mut unstored) = (vec![], 0);
    // The last row before the first one that is left for later. A run that goes on from this
    // one, should it be killed, begins there and not after it.
    let mut before = None;
    samples(old, after, &writer, |sample| {
        taken.requests.rows += 1;
        unstored += 1;
        match sample
            .made
            .map(|made| (made.taken(&known, into.read), made.request))
        {
            Ok((Taken::New, request)) => facts.push(Fact::from(request)),
            Ok((Taken::Known, _)) => taken.known += 1,
            Ok((Taken::Left(why), _)) | Err(why) => {
                if why == Why::Unread {
                    before.get_or_insert(sample.row - 1);
                }
                *taken.left.entry(why).or_default() += 1;
            }
        }
        // Also when nothing of it is new, a run that is killed has come this far.
        if facts.len() >= into.at_once || unstored >= 20 * into.at_once {
            let place = Some(Place::Requests(before.unwrap_or(sample.row)));
            taken.requests += &into.store(old, std::mem::take(&mut facts), place)?;
            unstored = 0;
            progress(Step::Requests, share(taken.requests.rows, of));
        }
        Ok(true)
    })?;
    taken.requests += &into.store(old, facts, None)?;
    progress(Step::Requests, 1.0);
    Ok(taken)
}
