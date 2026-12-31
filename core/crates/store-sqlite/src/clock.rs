//! Puts right what a clock that was ahead dated: see [`pacer_ports::Ledger::clock_says`].
//!
//! Every answer goes by the column `at`, so that is what moves. What a fact says itself
//! stays beside it, in `dated` or in its body, and goes into its key and into an export.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{
    AccountLink, CLOCK_SLACK_MS, Fact, FactKey, FromLater, UtcMs, WriterId, nobody_after, put_back,
};
use pacer_ports::{Batch, ChangeSet, Topic};
use rusqlite::{Connection, OptionalExtension};

use crate::counting::Writing;
use crate::error::Result;
use crate::limits::{Readings, Stored, select};
use crate::{owners, records};

/// Whether anything is dated later than a right clock can have. It nearly never is, and
/// this is asked each time that somebody asks for anything.
pub fn is_any_later(db: &Connection, now: UtcMs) -> Result<bool> {
    let later = now.0.saturating_add(CLOCK_SLACK_MS);
    let sql = "SELECT EXISTS (SELECT 1 FROM reading WHERE at > ?1) \
               OR EXISTS (SELECT 1 FROM record WHERE kind = 'account' AND at > ?1)";
    let mut select = db.prepare_cached(sql)?;
    Ok(select.query_row([later], |row| row.get(0))?)
}

/// What this machine said of limits and accounts, with the date it counts from.
enum Said {
    Reading(Box<Stored>),
    Link(i64, Box<AccountLink>),
}

impl Writing<'_> {
    pub fn clock_says(&mut self, now: UtcMs) -> Result<ChangeSet> {
        let (mut said, before) = self.said_here(now)?;
        let later = said.iter().map(|(key, said)| {
            let (at, begun) = match said {
                Said::Reading(stored) => (stored.reading.at, stored.reading.begun()),
                Said::Link(_, link) => (link.at, None),
            };
            let key = key.clone();
            FromLater { key, at, begun }
        });
        let dates = put_back(later.collect(), before, now);
        if dates.is_empty() {
            return self.written(BTreeSet::new());
        }
        self.next();
        let mut topics = BTreeSet::new();
        let (mut links, mut readings) = (Vec::new(), Vec::new());
        let last = dates.iter().map(|(_, at)| *at).max().unwrap_or(now);
        for (key, at) in dates {
            match said.remove(&key) {
                Some(Said::Reading(mut stored)) => {
                    let sql =
                        "UPDATE reading SET dated = coalesce(dated, at), at = ?2 WHERE n = ?1";
                    self.db.prepare_cached(sql)?.execute([stored.n, at.0])?;
                    stored.reading.at = at;
                    topics.insert(Topic::Limits);
                    self.unheard.extend(stored.reading.unheard_session());
                    readings.push(*stored);
                }
                Some(Said::Link(n, link)) => links.push((n, at, link)),
                None => {}
            }
        }
        // What was a link's where it was, and what is where it is now that all have moved.
        let mut reaches = Vec::new();
        for (_, _, link) in &links {
            reaches.push((link.clone(), owners::reach(self.db, link)?));
        }
        for (n, at, link) in &mut links {
            let sql = "UPDATE record SET at = ?2 WHERE n = ?1";
            self.db.prepare_cached(sql)?.execute([*n, at.0])?;
            link.at = *at;
        }
        let moved: Vec<_> = links
            .iter()
            .map(|(_, _, link)| link.as_ref().clone())
            .collect();
        for (_, _, link) in links {
            let reach = owners::reach(self.db, &link)?;
            topics.extend(Topic::of(&Fact::Account(link.as_ref().clone())));
            reaches.push((link, reach));
        }
        self.memory.owners.forget();
        self.move_unheard()?;
        self.find_owners(readings)?;
        for (link, reach) in &reaches {
            self.follow(link, reach)?;
        }
        self.settle_totals()?;
        let done = self.written(topics)?;
        let nobody = nobody_after(&moved, last).into_iter();
        let facts: Vec<_> = nobody.map(Fact::from).collect();
        if facts.is_empty() {
            return Ok(done);
        }
        let mut more = self.apply(Batch {
            facts,
            ..Batch::default()
        })?;
        let topics: BTreeSet<_> = done.topics.into_iter().chain(more.topics).collect();
        more.topics = topics.into_iter().collect();
        more.reach = done.reach.with(more.reach);
        Ok(more)
    }

    /// All that counts from after `now`, and when the last thing before it does.
    fn said_here(&mut self, now: UtcMs) -> Result<(BTreeMap<FactKey, Said>, Option<UtcMs>)> {
        let sql = "SELECT id FROM meta";
        let id: Option<String> = self.db.query_row(sql, [], |row| row.get(0)).optional()?;
        let id = WriterId::new(id.unwrap_or_default());
        let (mut said, mut before) = (BTreeMap::new(), None);
        for one in records::of_kind::<AccountLink>(self.db, "account", i64::MIN)? {
            if one.fact.writer != id {
                continue;
            }
            if one.at <= now {
                before = Some(one.at); // the oldest comes first
                continue;
            }
            let key = Fact::from(one.fact.clone()).key();
            said.insert(key, Said::Link(one.n, Box::new(one.link())));
        }
        let mut readings = Readings::default();
        let is_here = |stored: &Stored| stored.reading.writers().eq([&id]);
        for stored in readings.all(self.db, select!("at > ?1"), &[&now.0])? {
            if is_here(&stored) {
                said.insert(stored.key(), Said::Reading(Box::new(stored)));
            }
        }
        let sql = select!("at <= ?1 ORDER BY at DESC");
        readings.each(self.db, sql, &[&now.0], |stored| {
            let found = is_here(&stored);
            if found {
                before = before.max(Some(stored.reading.at));
            }
            found
        })?;
        Ok((said, before))
    }
}
