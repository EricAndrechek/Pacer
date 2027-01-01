//! What was read of the limits, for who asks for it again while nothing was stored that it is
//! read from.
//!
//! A daemon is asked for them some hundred times a minute: by each look of every command that
//! waits, by the app, and by its own alerts, estimates and widgets after every news. Each read
//! the last hours of every limit, thousands of readings, to find what the one before it had
//! found a second ago: a quarter of all that a daemon did on a Mac with thirty sessions. A
//! reading is stored every few seconds at the most.
//!
//! An answer from here is the one that the tables give, whatever moment it is about. A command
//! asks once and ends, and one that waits must stay small, so only who says so keeps any
//! ([`crate::SqliteStore::remember_limits`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use pacer_domain::{AccountId, LIMIT_BUCKET_MS, LimitId, LimitReading, UtcMs};
use rusqlite::Connection;

use crate::error::Result;
use crate::limits::{self, Readings};

/// So many readings are kept, of all limits together: at the most 9 MB, and where a stretch would
/// make them more it is read each time. The hours that a limit is judged by are some hundred of
/// each, or a thousand where thirty sessions use its account: 7,900 of six accounts on 2026-12-31.
const MOST: usize = 20_000;

/// And so many of one limit: a whole week of readings is asked for once, and is one block of more
/// than macOS uses again soon (docs/cost.md, "Whose the limits are").
const MOST_OF_ONE: usize = 4_000;

/// Where the tables end that the limits are read from. While that stays, so does all that is
/// read of them. A reading that is stored, or a better copy of one, is a new row, and one
/// becomes another account's by a link, which is a new row too, or with a reading. Only what a
/// clock that was ahead dated is put right where it is (clock.rs), by whatever program of this
/// computer: all that this one said since, and so the latest of it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ends {
    /// The number of the newest reading, and of the newest link to an account.
    pub readings: i64,
    pub links: i64,
    /// When the latest of each was.
    pub last_reading: i64,
    pub last_link: i64,
    /// The store's last change, where another computer said what is latest: that is not put
    /// right here, and would hide that something was. Then nothing outlasts a change.
    pub hidden: Option<i64>,
}

type Found = Arc<Vec<LimitReading>>;

#[derive(Default)]
struct Kept {
    /// The store's last change when it was last looked at, and where the tables ended.
    of: Option<(i64, Ends)>,
    /// Of every account.
    latest: Option<Found>,
    /// With the moments that it holds for: until the first window ends of those that are open.
    open: Option<(Range<UtcMs>, Found)>,
    /// By the limit, from when on.
    histories: HashMap<LimitId, (UtcMs, Found)>,
    /// How many readings that is, of all limits.
    many: usize,
}

/// All that is remembered of one store, whoever reads it on whatever connection.
#[derive(Default)]
pub struct Again(Mutex<Kept>);

/// The same, as one read may use it: of the moment that this sees the store at.
pub struct Seen<'a> {
    again: &'a Again,
    ends: Ends,
}

impl Again {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For a read that sees the store after `change`. `ends` is asked only where something was
    /// stored since anybody read a limit.
    pub fn at(&self, change: i64, ends: impl FnOnce() -> Result<Ends>) -> Result<Seen<'_>> {
        let known = self.kept().of;
        if let Some((_, ends)) = known.filter(|(of, _)| *of == change) {
            return Ok(Seen { again: self, ends });
        }
        let ends = ends()?;
        let mut kept = self.kept();
        match &mut kept.of {
            Some((of, known)) if *known == ends => *of = change,
            _ => {
                *kept = Kept {
                    of: Some((change, ends)),
                    ..Kept::default()
                }
            }
        }
        Ok(Seen { again: self, ends })
    }

    pub fn forget(&self) {
        *self.kept() = Kept::default();
    }
}

impl Seen<'_> {
    /// What is kept, unless another read has seen the store at another moment since.
    fn kept(&self) -> Option<MutexGuard<'_, Kept>> {
        let kept = self.again.kept();
        let is_it = kept.of.is_some_and(|(_, ends)| ends == self.ends);
        is_it.then_some(kept)
    }

    /// Whether every reading is of before `now`: then the last of them are the last ones at any
    /// later moment too.
    fn is_all_before(&self, now: UtcMs) -> bool {
        self.ends.last_reading <= now.0
    }

    /// See [`limits::latest`].
    pub fn latest(
        &self,
        db: &Connection,
        readings: &mut Readings,
        account: Option<&AccountId>,
        until: UtcMs,
    ) -> Result<Vec<LimitReading>> {
        if !self.is_all_before(until) {
            return limits::latest(db, readings, account, until);
        }
        let known = self.kept().and_then(|kept| kept.latest.clone());
        let latest = match known {
            Some(latest) => latest,
            None => {
                let found = Arc::new(limits::latest(db, readings, None, until)?);
                if let Some(mut kept) = self.kept() {
                    kept.latest = Some(Arc::clone(&found));
                }
                found
            }
        };
        let is_its = |it: &&LimitReading| account.is_none() || it.account.as_ref() == account;
        Ok(latest.iter().filter(is_its).cloned().collect())
    }

    /// See [`limits::open`].
    pub fn open(
        &self,
        db: &Connection,
        readings: &mut Readings,
        now: UtcMs,
    ) -> Result<Vec<LimitReading>> {
        if !self.is_all_before(now) {
            return limits::open(db, readings, now);
        }
        let known = self.kept().and_then(|kept| kept.open.clone());
        if let Some((_, open)) = known.filter(|(holds, _)| holds.contains(&now)) {
            return Ok(open.to_vec());
        }
        let found = limits::open(db, readings, now)?;
        let until = limits::next_end(db, now)?.unwrap_or(UtcMs(i64::MAX));
        if let Some(mut kept) = self.kept() {
            kept.open = Some((now..until, Arc::new(found.clone())));
        }
        Ok(found)
    }

    /// See [`limits::history`].
    pub fn history(
        &self,
        db: &Connection,
        readings: &mut Readings,
        limit: &LimitId,
        since: UtcMs,
    ) -> Result<Vec<LimitReading>> {
        let known = self
            .kept()
            .and_then(|kept| kept.histories.get(limit).cloned());
        let known = match known {
            Some((from, known)) if from == since => return Ok(known.to_vec()),
            Some((from, known)) if from < since => known,
            _ => {
                let found = limits::history(db, readings, limit, since)?;
                self.keep(limit, since, &found);
                return Ok(found);
            }
        };
        // Copies of a reading are of one minute, and one of them stands for all. Where `since`
        // is in the middle of one that something was heard in, only those from then on count,
        // and which stands for them the tables say.
        let begun = since.0.rem_euclid(LIMIT_BUCKET_MS);
        let next = UtcMs(since.0.saturating_add(LIMIT_BUCKET_MS - begun));
        let from = |at: UtcMs| known.partition_point(|reading| reading.at < at);
        let whole = match begun {
            0 => from(since),
            _ => from(next),
        };
        let minute = UtcMs(since.0.saturating_sub(begun));
        let is_cut = begun != 0 && from(minute) < whole;
        let mut found = match is_cut {
            true => limits::within(db, readings, limit, &(since..next))?,
            false => Vec::with_capacity(known.len() - whole),
        };
        found.extend_from_slice(&known[whole..]);
        Ok(found)
    }

    fn keep(&self, limit: &LimitId, since: UtcMs, found: &[LimitReading]) {
        let Some(mut kept) = self.kept() else {
            return;
        };
        let before = kept.histories.get(limit).map_or(0, |(_, its)| its.len());
        let many = kept.many - before + found.len();
        if many <= MOST && found.len() <= MOST_OF_ONE {
            let found = Arc::new(found.to_vec());
            kept.histories.insert(limit.clone(), (since, found));
            kept.many = many;
        }
    }
}
