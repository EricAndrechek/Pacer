//! From facts to sums, and back when a fact is replaced or turns out to be someone
//! else's.
//!
//! What a request adds is worked out again when it is taken away, from the copies
//! that are still stored and the rules the sums follow, so nothing about it has to be
//! kept but the row it was added to. The rules are `pacer_domain`'s.

use std::ops::Range;

use pacer_domain::{
    AccountId, AccountLink, Fact, ProviderId, Request, SessionId, Usage, UsageTotal, UtcMs, settle,
};
use pacer_ports::{ChangeSet, Deriver};
use rusqlite::{Connection, params};

use crate::error::{Result, UNREADABLE};
use crate::limits::Readings;
use crate::owners::Owners;
use crate::places::Places;
use crate::requests::{self, Stored};
use crate::said::Lists;
use crate::sums::{Key, Sums, slot_of};
use crate::texts::{self, Texts};
use crate::totals::Totals;
use crate::works::Works;

/// The version of the rules in `pacer_domain` that say what counts, when and whose it
/// was: `settle`, `AccountLinks`, `UsageTotal::covers`, `Usage::of_request` and
/// `UtcMs::slot`. **Raise it when one of them answers differently**: sums made by the
/// old rule cannot be undone by the new one, so a store with another number counts
/// everything again ([`Writing::count_everything`]).
pub const COUNTING: i64 = 3;

/// This version of Pacer, as a number that the next one's is above.
pub const PACER: i64 = part(env!("CARGO_PKG_VERSION_MAJOR")) * 1_000_000
    + part(env!("CARGO_PKG_VERSION_MINOR")) * 1_000
    + part(env!("CARGO_PKG_VERSION_PATCH"));

#[allow(clippy::panic)] // while it is compiled, not while it runs
const fn part(text: &str) -> i64 {
    match i64::from_str_radix(text, 10) {
        Ok(number) if number < 1_000 => number,
        _ => panic!("a version is three numbers below 1000"),
    }
}

/// What a writer remembers from one batch to the next. All of it is also in the store,
/// so it is thrown away when a batch is, which may have put something in it.
#[derive(Default)]
pub struct Memory {
    pub texts: Texts,
    pub lists: Lists,
    pub requests: requests::Writer,
    pub reader: requests::Reader,
    pub readings: Readings,
    pub sums: Sums,
    pub works: Works,
    pub places: Places,
    pub owners: Owners,
    pub totals: Totals,
}

/// One transaction of the writer.
pub struct Writing<'a> {
    pub db: &'a Connection,
    pub memory: &'a mut Memory,
    pub derive: &'a dyn Deriver,
    /// The number of the last change.
    pub n: i64,
    pub done: ChangeSet,
    /// Sessions whose readings have another account than before, or none, because of when
    /// they were unheard.
    pub unheard: Vec<(ProviderId, SessionId, UtcMs)>,
}

impl Writing<'_> {
    pub fn next(&mut self) -> i64 {
        self.n += 1;
        self.n
    }

    /// Stores a request, or makes one of it and the copy that is there. Says whether
    /// that changed anything.
    pub fn request(&mut self, new: Request) -> Result<bool> {
        let mut copies = self.memory.reader.copies(self.db, &new)?;
        let found = copies
            .iter()
            .position(|copy| copy.request.is_same_fact(&new));
        let Some(position) = found else {
            self.done.added += 1;
            self.take_away(&copies)?;
            copies.push(Stored {
                n: self.next(),
                used: None,
                settled: None,
                request: new,
            });
            self.count(copies, self.n)?;
            return Ok(true);
        };
        let old = copies[position].request.clone();
        let Fact::Request(merged) = Fact::from(old.clone()).merge(Fact::from(new)) else {
            return Err(UNREADABLE);
        };
        if merged == old {
            self.done.unchanged += 1;
            return Ok(false);
        }
        self.done.improved += 1;
        self.done.reach.stored(old.at);
        self.take_away(&copies)?;
        self.say(&old, -1)?;
        let mut delete = self.db.prepare_cached("DELETE FROM request WHERE n = ?1")?;
        delete.execute([copies[position].n])?;
        copies[position].n = self.next();
        copies[position].request = merged;
        self.count(copies, self.n)?;
        Ok(true)
    }

    /// That one more stored request says what this one does, or with -1 one less.
    fn say(&mut self, request: &Request, more: i64) -> Result<()> {
        let Memory {
            texts,
            works,
            places,
            ..
        } = &mut *self.memory;
        places.say(self.db, texts, self.derive, request, more)?;
        works.say(self.db, texts, self.derive, request, more)
    }

    /// Takes every copy of one request out of the sums.
    fn take_away(&mut self, copies: &[Stored]) -> Result<()> {
        if copies.iter().all(|copy| copy.used.is_none()) {
            return Ok(());
        }
        for one in settle(copies.iter().map(|copy| copy.request.clone()).collect()) {
            let home = copies.iter().find(|copy| copy.request.is_same_fact(&one));
            let used = home.and_then(|home| home.used).ok_or(UNREADABLE)?;
            self.take(used, &one)?;
        }
        Ok(())
    }

    fn take(&mut self, used: i64, request: &Request) -> Result<()> {
        let usage = Usage::of_request(request, self.derive.cost(request));
        self.memory.sums.take(self.db, used, request.at, &usage)?;
        if self.memory.totals.any(self.db)? {
            let Key { account, .. } = self.memory.sums.key(self.db, used)?;
            let account = read_account(self.db, account)?;
            self.memory
                .totals
                .changed(self.db, request, account.as_ref())?;
        }
        Ok(())
    }

    /// Adds every copy of one request to the sums, as [`settle`] makes one of them, and
    /// stores where. The copy that became change `new` is not stored yet.
    fn count(&mut self, mut copies: Vec<Stored>, new: i64) -> Result<()> {
        let before: Vec<_> = copies
            .iter()
            .map(|copy| (copy.used, copy.settled))
            .collect();
        if let [only] = copies.as_mut_slice() {
            (only.used, only.settled) = (Some(self.add(&only.request)?), None);
        } else {
            let settled = settle(copies.iter().map(|copy| copy.request.clone()).collect());
            for copy in &mut copies {
                let counted = settled.iter().find(|one| one.is_same_fact(&copy.request));
                copy.used = counted.map(|one| self.add(one)).transpose()?;
                let completed = counted.filter(|one| **one != copy.request);
                copy.settled = completed.map(|one| one.at.0);
            }
        }
        for (copy, before) in copies.iter().zip(before) {
            // How far back this reaches: every copy that is counted otherwise now, as it was
            // counted and as it is.
            if copy.n == new || (copy.used, copy.settled) != before {
                let times = [Some(copy.request.at.0), copy.settled, before.1];
                for at in times.into_iter().flatten() {
                    self.done.reach.stored(UtcMs(at));
                }
            }
            if copy.n == new {
                let memory = &mut *self.memory;
                let names = (&mut memory.texts, &mut memory.lists);
                memory.requests.insert(self.db, names, copy)?;
                self.say(&copy.request, 1)?;
            } else if (copy.used, copy.settled) != before {
                let sql = "UPDATE request SET used = ?2, settled = ?3 WHERE n = ?1";
                let mut update = self.db.prepare_cached(sql)?;
                update.execute(params![copy.n, copy.used, copy.settled])?;
            }
        }
        Ok(())
    }

    /// Adds a settled request to the sums, and says to which row.
    fn add(&mut self, request: &Request) -> Result<i64> {
        let account = self.memory.owners.of_request(self.db, request)?;
        self.add_for(request, account.as_ref())
    }

    fn add_for(&mut self, request: &Request, account: Option<&AccountId>) -> Result<i64> {
        let Memory {
            texts,
            sums,
            works,
            places,
            totals,
            ..
        } = &mut *self.memory;
        let place = places.of(self.db, texts, self.derive, request)?;
        let key = Key {
            slot: slot_of(request.at),
            work: works.of_request(self.db, texts, self.derive, request, place)?,
            account: texts.id_or_none(self.db, account.map(AccountId::as_str))?,
        };
        let used = sums.row(self.db, key)?;
        let usage = Usage::of_request(request, self.derive.cost(request));
        sums.add(self.db, used, request.at, &usage)?;
        totals.changed(self.db, request, account)?;
        Ok(used)
    }

    /// Writes the sums when many are held. Only between one fact and the next.
    pub fn make_room(&mut self) -> Result<()> {
        if self.memory.sums.is_full() {
            self.memory.sums.write(self.db)?;
        }
        Ok(())
    }

    /// Moves requests to the account they are now known to belong to, after `link` was
    /// stored or got another date. Only those in its reach are looked at.
    pub fn move_requests(&mut self, link: &AccountLink, reach: &Range<UtcMs>) -> Result<()> {
        self.memory.sums.write(self.db)?;
        for used in self.sums_within(link, reach)? {
            let account = self.memory.sums.key(self.db, used)?.account;
            let account = read_account(self.db, account)?;
            for stored in self.memory.reader.counted_in(self.db, used, 0, i64::MAX)? {
                let owner = self.memory.owners.of_request(self.db, &stored.request)?;
                if owner != account {
                    self.done.reach.moved(stored.request.at);
                    self.move_request(used, &stored, owner.as_ref())?;
                }
            }
            self.make_room()?;
        }
        Ok(())
    }

    /// From the row of `usage` it was counted in to the one where it belongs.
    fn move_request(
        &mut self,
        used: i64,
        stored: &Stored,
        account: Option<&AccountId>,
    ) -> Result<()> {
        self.take(used, &stored.request)?;
        let moved = self.add_for(&stored.request, account)?;
        let sql = "UPDATE request SET used = ?2 WHERE n = ?1";
        self.db.prepare_cached(sql)?.execute([stored.n, moved])?;
        Ok(())
    }

    /// Gives a folder, or with `None` every folder, the projects it has now. Where they
    /// begin at other times than before, the requests made there move.
    pub fn find_projects(&mut self, folder: Option<&str>) -> Result<()> {
        let Memory { texts, places, .. } = &mut *self.memory;
        let moved = places.find_projects(self.db, texts, self.derive, folder)?;
        if moved.is_empty() {
            return Ok(());
        }
        self.memory.sums.write(self.db)?;
        for place in &moved {
            let sql =
                "SELECT usage.id FROM work JOIN usage ON usage.work = work.id WHERE place = ?1";
            let mut select = self.db.prepare_cached(sql)?;
            let sums = select.query_map([place], |row| row.get(0))?;
            for used in sums.collect::<rusqlite::Result<Vec<i64>>>()? {
                let account = self.memory.sums.key(self.db, used)?.account;
                let account = read_account(self.db, account)?;
                for stored in self.memory.reader.counted_in(self.db, used, 0, i64::MAX)? {
                    self.move_request(used, &stored, account.as_ref())?;
                }
                self.make_room()?;
            }
        }
        Ok(())
    }

    /// The rows of `usage` a link can be about: its session's, or, as a row does not say
    /// which login it was, all of the provider's in that time.
    fn sums_within(&mut self, link: &AccountLink, reach: &Range<UtcMs>) -> Result<Vec<i64>> {
        let (from, to) = (slot_of(reach.start), slot_of(reach.end));
        let Some(provider) = texts::find(self.db, link.provider.as_str())? else {
            return Ok(vec![]);
        };
        let session = match &link.session {
            Some(session) => match texts::find(self.db, session.as_str())? {
                Some(session) => Some(session),
                None => return Ok(vec![]),
            },
            None => None,
        };
        let sql = match session {
            Some(_) => {
                "SELECT usage.id FROM work JOIN usage ON usage.work = work.id \
                 WHERE work.session = ?1 AND work.provider = ?2 AND slot BETWEEN ?3 AND ?4"
            }
            None => {
                "SELECT usage.id FROM usage CROSS JOIN work ON usage.work = work.id \
                 WHERE ?1 IS NULL AND work.provider = ?2 AND slot BETWEEN ?3 AND ?4"
            }
        };
        let mut select = self.db.prepare_cached(sql)?;
        let found = select.query_map(params![session, provider, from, to], |row| row.get(0))?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    }

    /// Counts totals again whose requests changed, or that changed themselves.
    pub fn settle_totals(&mut self) -> Result<()> {
        for (n, total) in self.memory.totals.take_unsure() {
            self.memory.sums.write(self.db)?;
            self.settle_total(n, &total)?;
        }
        Ok(())
    }

    fn settle_total(&mut self, n: i64, total: &UsageTotal) -> Result<()> {
        let stands = self.memory.totals.standing(self.db, n)?;
        let covers = self.covers_any(total)?;
        let usage = Usage::of_total(total, None);
        let at = total.counted_at();
        match (stands, covers) {
            (Some(used), true) => {
                self.memory.totals.lay_down(self.db, n)?;
                self.memory.sums.take(self.db, used, at, &usage)
            }
            (None, false) => {
                let Memory {
                    texts,
                    sums,
                    works,
                    totals,
                    ..
                } = &mut *self.memory;
                let account = total.account.as_ref().map(AccountId::as_str);
                let key = Key {
                    slot: slot_of(at),
                    work: works.of_total(self.db, texts, self.derive, total)?,
                    account: texts.id_or_none(self.db, account)?,
                };
                let used = sums.row(self.db, key)?;
                sums.add(self.db, used, at, &usage)?;
                totals.stand(self.db, n, used, at)
            }
            _ => Ok(()),
        }
    }

    /// Whether a counted request is part of this total.
    fn covers_any(&mut self, total: &UsageTotal) -> Result<bool> {
        let Some(provider) = texts::find(self.db, total.provider.as_str())? else {
            return Ok(false);
        };
        let session = match &total.session {
            Some(session) => match texts::find(self.db, session.as_str())? {
                Some(session) => Some(session),
                None => return Ok(false),
            },
            None => None,
        };
        let from = total.from.map_or(i64::MIN, slot_of);
        let to = total.to.map_or(i64::MAX, slot_of);
        let sql = match session {
            Some(_) => {
                "SELECT usage.id, usage.account FROM work JOIN usage ON usage.work = work.id \
                 WHERE work.session = ?1 AND work.provider = ?2 AND slot BETWEEN ?3 AND ?4"
            }
            None => {
                "SELECT usage.id, usage.account FROM usage CROSS JOIN work ON usage.work = work.id \
                 WHERE ?1 IS NULL AND work.provider = ?2 AND slot BETWEEN ?3 AND ?4"
            }
        };
        let mut select = self.db.prepare_cached(sql)?;
        let mut rows = select.query(params![session, provider, from, to])?;
        while let Some(row) = rows.next()? {
            let account = read_account(self.db, row.get(1)?)?;
            if total.account.is_some() && account.is_some() && total.account != account {
                continue;
            }
            let counted = self
                .memory
                .reader
                .counted_in(self.db, row.get(0)?, 0, i64::MAX)?;
            if counted
                .iter()
                .any(|one| total.covers(&one.request, account.as_ref()))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Makes every sum again from the facts.
    pub fn count_everything(&mut self) -> Result<()> {
        *self.memory = Memory::default();
        self.db.execute_batch(
            "DELETE FROM usage; DELETE FROM standing; DELETE FROM reprice; DELETE FROM work; \
             DELETE FROM model; DELETE FROM place;",
        )?;
        // In parts: SQLite keeps the old pages of one statement until it is done.
        let mut from = 0;
        while from <= self.n {
            let sql = "UPDATE request SET used = NULL, settled = NULL WHERE n BETWEEN ?1 AND ?2";
            self.db.execute(sql, [from, from + 49_999])?;
            from += 50_000;
        }
        let (mut reader, mut after) = (requests::Reader::default(), 0);
        loop {
            let page = reader.after(self.db, after, 1_000)?;
            let Some(last) = page.last() else { break };
            after = last.n;
            for stored in page {
                self.say(&stored.request, 1)?;
                let copies = self.memory.reader.copies(self.db, &stored.request)?;
                // All of them at the first one.
                if copies.iter().all(|copy| copy.n >= stored.n) {
                    self.count(copies, 0)?;
                }
                self.make_room()?;
            }
        }
        self.memory.totals.doubt_all(self.db)?;
        self.settle_totals()?;
        self.memory.sums.write(self.db)?;
        self.memory.places.write(self.db)?;
        self.memory.works.write(self.db)
    }
}

fn read_account(db: &Connection, account: i64) -> Result<Option<AccountId>> {
    match account {
        0 => Ok(None),
        id => Ok(Some(AccountId::new(texts::read(db, id)?))),
    }
}
