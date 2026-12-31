//! Readings of limits as rows, each in the series it is now known to belong to.
//!
//! A reading that names no account is about the one its session or login had at that
//! moment, and one session can have several over time. So which series such a reading is
//! in is kept for each one, and changes when a link is learned. The latest of every
//! series is then one step in an index for each, however many readings there are.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;

use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Fact, FactKey, LIMIT_BUCKET_MS, LimitId, LimitModel,
    LimitReading, ProviderId, SessionId, UtcMs, settle_limits,
};
use pacer_ports::EndedLimit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};

use crate::counting::Writing;
use crate::error::{Result, UNREADABLE};
use crate::{pack, said, texts};

/// The fields of a reading with a column of their own, by their names in a record.
const COLUMNS: [&str; 4] = ["at", "session", "fraction", "resets"];
const VARIES: [&str; 3] = ["used", "left", "starts"];
/// What is nearest to a minute is less than this from it.
const HALF_A_MINUTE: i64 = 30_000;
/// How many different things said to remember.
const REMEMBERED: usize = 2_000;

macro_rules! select {
    ($which:literal) => {
        concat!(
            "SELECT n, series, said, session, at, fraction, resets, rest, dated FROM reading WHERE ",
            $which
        )
    };
}

pub(crate) use select;

pub struct Stored {
    pub n: i64,
    series: i64,
    /// With the date it counts from.
    pub reading: LimitReading,
    /// Its own, when that is another.
    dated: Option<UtcMs>,
}

impl Stored {
    pub fn key(&self) -> FactKey {
        let at = self.dated.unwrap_or(self.reading.at);
        let reading = self.reading.clone();
        Fact::from(LimitReading { at, ..reading }).key()
    }

    /// What was said.
    pub fn fact(self) -> LimitReading {
        let at = self.dated.unwrap_or(self.reading.at);
        LimitReading { at, ..self.reading }
    }
}

/// What was read and written lately.
#[derive(Default)]
pub struct Readings {
    /// With what they say besides, which for most is nothing or the same again: by the list
    /// and a hash of the rest, so that a row that says what one before it said is read without
    /// a copy of its text. Two that share a hash take each other's place.
    said: HashMap<(i64, i64), (Option<String>, LimitReading)>,
    sessions: HashMap<i64, SessionId>,
    series: HashMap<String, i64>,
}

impl Readings {
    pub fn all(
        &mut self,
        db: &Connection,
        sql: &str,
        values: &[&dyn ToSql],
    ) -> Result<Vec<Stored>> {
        let mut all = Vec::new();
        self.each(db, sql, values, |stored| {
            all.push(stored);
            false
        })?;
        Ok(all)
    }

    /// Until `is_enough` says so.
    pub fn each(
        &mut self,
        db: &Connection,
        sql: &str,
        values: &[&dyn ToSql],
        mut is_enough: impl FnMut(Stored) -> bool,
    ) -> Result<()> {
        let mut select = db.prepare_cached(sql)?;
        let mut rows = select.query(values)?;
        while let Some(row) = rows.next()? {
            if is_enough(self.read(db, row)?) {
                break;
            }
        }
        Ok(())
    }

    /// When each of the readings of a session came that say it is unheard.
    pub fn unheard(
        &mut self,
        db: &Connection,
        session: &SessionId,
    ) -> Result<Vec<(ProviderId, SessionId, UtcMs)>> {
        let Some(session) = texts::find(db, session.as_str())? else {
            return Ok(vec![]);
        };
        // `open` again, as the index of open readings says it: SQLite does not take `open = 2`
        // to say so, and read the whole table for every session it was asked about.
        let sql = select!("open AND session = ?1 AND open = 2");
        let found = self.all(db, sql, &[&session])?;
        let readings = found.iter().map(|stored| &stored.reading);
        Ok(readings.filter_map(LimitReading::unheard_session).collect())
    }

    /// Those that changed after `n`, in that order.
    pub fn after(&mut self, db: &Connection, n: i64, limit: i64) -> Result<Vec<Stored>> {
        self.all(db, select!("n > ?1 ORDER BY n LIMIT ?2"), &[&n, &limit])
    }

    fn session(&mut self, db: &Connection, id: i64) -> Result<SessionId> {
        if let Some(session) = self.sessions.get(&id) {
            return Ok(session.clone());
        }
        let session = SessionId::new(texts::read(db, id)?);
        if self.sessions.len() >= REMEMBERED {
            self.sessions.clear();
        }
        self.sessions.insert(id, session.clone());
        Ok(session)
    }

    fn read(&mut self, db: &Connection, row: &Row) -> Result<Stored> {
        let said: i64 = row.get(2)?;
        let rest = match row.get_ref(7)? {
            ValueRef::Null => None,
            text => Some(text.as_str().map_err(|_| UNREADABLE)?),
        };
        let says = (said, rest.map_or(0, pack::hash));
        let mut reading = match self.said.get(&says) {
            Some((kept, reading)) if kept.as_deref() == rest => reading.clone(),
            _ => {
                let reading: LimitReading = said::read(db, said, rest, ",\"at\":0")?;
                if self.said.len() >= REMEMBERED {
                    self.said.clear();
                }
                let kept = (rest.map(str::to_owned), reading.clone());
                self.said.insert(says, kept);
                reading
            }
        };
        reading.session = match row.get(3)? {
            0 => None,
            id => Some(self.session(db, id)?),
        };
        reading.at = UtcMs(row.get(4)?);
        reading.amount.fraction = row.get(5)?;
        reading.resets = row.get::<_, Option<i64>>(6)?.map(UtcMs);
        Ok(Stored {
            n: row.get(0)?,
            series: row.get(1)?,
            reading,
            dated: row.get::<_, Option<i64>>(8)?.map(UtcMs),
        })
    }
}

impl Writing<'_> {
    /// Stores a reading, or makes one of it and the copy that is there. Says whether
    /// that changed anything.
    pub fn reading(&mut self, new: LimitReading) -> Result<bool> {
        let is_news = self.limit_model(new.model_of_number())?;
        let is_kept = self.keep_reading(new)?;
        if is_news && !is_kept {
            self.next();
        }
        Ok(is_news || is_kept)
    }

    fn limit_model(&mut self, seen: Option<LimitModel>) -> Result<bool> {
        let Some(seen) = seen else {
            return Ok(false);
        };
        let sql = "INSERT OR IGNORE INTO limit_model VALUES (?1, ?2, ?3)";
        let values = params![seen.provider.as_str(), seen.number, seen.model];
        Ok(self.db.prepare_cached(sql)?.execute(values)? > 0)
    }

    fn keep_reading(&mut self, new: LimitReading) -> Result<bool> {
        let new = Fact::from(new);
        let key = new.key();
        // The minute, which is part of the key, and some of its hash: what is read one
        // after the other lies together, and a batch changes few pages of the index.
        let minute = new.at().0.div_euclid(LIMIT_BUCKET_MS);
        let hash = minute << 20 | pack::hash(key.as_str()) & 0xf_ffff;
        let same_hash = self
            .memory
            .readings
            .all(self.db, select!("hash = ?1"), &[&hash])?;
        for stored in same_hash {
            let (n, counts_from, dated) = (stored.n, stored.reading.at, stored.dated);
            let old = Fact::from(stored.fact());
            if old.key() != key {
                continue;
            }
            let kept = old.clone().merge(new);
            if kept == old {
                self.done.unchanged += 1;
                return Ok(false);
            }
            let mut delete = self.db.prepare_cached("DELETE FROM reading WHERE n = ?1")?;
            delete.execute([n])?;
            self.done.improved += 1;
            // Put back with the one it replaces, unless it is the other one's date now.
            let put_back = (dated.is_some() && kept.at() == old.at()).then_some(counts_from);
            if let Fact::Limit(old) = old {
                // Whatever it said of its session came at another moment, if at all.
                self.unheard.extend(old.unheard_session());
            }
            return self.insert_reading(hash, kept, put_back);
        }
        self.done.added += 1;
        self.insert_reading(hash, new, None)
    }

    fn insert_reading(&mut self, hash: i64, fact: Fact, put_back: Option<UtcMs>) -> Result<bool> {
        let Fact::Limit(mut reading) = fact else {
            return Err(UNREADABLE);
        };
        let dated = put_back.is_some().then_some(reading.at.0);
        reading.at = put_back.unwrap_or(reading.at);
        let n = self.next();
        if self.memory.owners.is_ended_by(self.db, &reading)? {
            self.unheard.extend(reading.unheard_session());
        }
        let series = self.series_of(&reading)?;
        let (texts, lists) = (&mut self.memory.texts, &mut self.memory.lists);
        let said = lists.say(self.db, texts, &reading, &COLUMNS, &VARIES)?;
        let session = reading.session.as_ref().map(SessionId::as_str);
        let session = texts.id_or_none(self.db, session)?;
        let resets = reading.resets.map(|at| at.0);
        let mut insert = self.db.prepare_cached(
            "INSERT INTO reading VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        insert.execute(params![
            n,
            hash,
            series,
            said.id,
            session,
            reading.at.0,
            reading.amount.fraction,
            resets,
            said.rest,
            match reading.unheard_session() {
                Some(_) => 2,
                None => i64::from(reading.account.is_none()),
            },
            dated,
        ])?;
        Ok(true)
    }

    /// The series of a reading whose account is looked up when it names none.
    fn series_of(&mut self, reading: &LimitReading) -> Result<i64> {
        let mut reading = reading.clone();
        reading.account = self.memory.owners.of_reading(self.db, &reading)?;
        let key = reading.series().to_string();
        if let Some(id) = self.memory.readings.series.get(&key) {
            return Ok(*id);
        }
        let mut find = self
            .db
            .prepare_cached("SELECT id FROM series WHERE key = ?1")?;
        let id = match find.query_row([&key], |row| row.get(0)).optional()? {
            Some(id) => id,
            None => {
                let texts = &mut self.memory.texts;
                let limit = texts.id(self.db, &limit_text(&reading.limit()))?;
                let account = reading.account.as_ref().map(AccountId::as_str);
                let account = texts.id_or_none(self.db, account)?;
                let sql = "INSERT INTO series (key, \"limit\", account) VALUES (?1, ?2, ?3)";
                self.db
                    .prepare_cached(sql)?
                    .execute(params![key, limit, account])?;
                self.db.last_insert_rowid()
            }
        };
        if self.memory.readings.series.len() >= REMEMBERED {
            self.memory.readings.series.clear();
        }
        self.memory.readings.series.insert(key, id);
        Ok(id)
    }

    /// Moves readings to the account they are now known to belong to, after `link` was
    /// stored or got another date. Only those in its reach are looked at.
    pub fn move_readings(&mut self, link: &AccountLink, reach: &Range<UtcMs>) -> Result<()> {
        let (from, to) = (reach.start.0, reach.end.0);
        let readings = &mut self.memory.readings;
        let found = match &link.session {
            Some(session) => {
                let Some(session) = texts::find(self.db, session.as_str())? else {
                    return Ok(());
                };
                let sql = select!("open AND session = ?1 AND at >= ?2 AND at < ?3");
                readings.all(self.db, sql, &[&session, &from, &to])?
            }
            None => readings.all(
                self.db,
                select!("open AND at >= ?1 AND at < ?2"),
                &[&from, &to],
            )?,
        };
        // How far back the link reaches among the readings.
        if let Some(at) = self.find_owners(found)? {
            self.done.reach.reread(at);
        }
        Ok(())
    }

    /// The same for the sessions that are not heard any more, or since another moment.
    pub fn move_unheard(&mut self) -> Result<()> {
        let sessions = std::mem::take(&mut self.unheard).into_iter();
        let sessions: BTreeSet<_> = sessions.map(|(_, session, _)| session).collect();
        self.memory.owners.unheard(&sessions);
        for session in sessions {
            let Some(session) = texts::find(self.db, session.as_str())? else {
                continue;
            };
            let sql = select!("open AND session = ?1");
            let found = self.memory.readings.all(self.db, sql, &[&session])?;
            self.find_owners(found)?;
        }
        Ok(())
    }

    /// Says the earliest of them that is another's now.
    pub fn find_owners(&mut self, of: Vec<Stored>) -> Result<Option<UtcMs>> {
        let mut earliest: Option<UtcMs> = None;
        for stored in of {
            let series = self.series_of(&stored.reading)?;
            if series != stored.series {
                let mut update = self
                    .db
                    .prepare_cached("UPDATE reading SET series = ?2 WHERE n = ?1")?;
                update.execute([stored.n, series])?;
                let at = stored.reading.at;
                earliest = Some(earliest.map_or(at, |was| was.min(at)));
            }
        }
        Ok(earliest)
    }
}

/// A limit as one text that no other has.
fn limit_text(limit: &LimitId) -> String {
    let LimitId {
        provider,
        account,
        window,
        scope,
        scope_of,
    } = limit;
    serde_json::to_string(&(provider, account, window, scope, scope_of)).unwrap_or_default()
}

/// See [`pacer_ports::Views::latest_limits`].
pub fn latest(
    db: &Connection,
    readings: &mut Readings,
    account: Option<&AccountId>,
    until: UtcMs,
) -> Result<Vec<LimitReading>> {
    let only = match account {
        Some(account) => match texts::find(db, account.as_str())? {
            Some(account) => Some(account),
            None => return Ok(vec![]),
        },
        None => None,
    };
    let series = "SELECT id, account, (SELECT max(at) FROM reading WHERE series = series.id AND at <= ?2) \
                  FROM series WHERE ?1 IS NULL OR account = ?1 ORDER BY key";
    let mut select = db.prepare_cached(series)?;
    let mut rows = select.query(params![only, until.0])?;
    let mut latest = Vec::new();
    while let Some(row) = rows.next()? {
        // A series can be empty, when all its readings found another account.
        let Some(at) = row.get::<_, Option<i64>>(2)? else {
            continue;
        };
        let copies = copies(db, readings, row.get(0)?, at, until.0)?;
        latest.extend(of_account(db, row.get(1)?, copies)?.pop());
    }
    Ok(latest)
}

/// What a series said in the minute of `at`, up to `until`: every copy of one reading.
fn copies(
    db: &Connection,
    readings: &mut Readings,
    series: i64,
    at: i64,
    until: i64,
) -> Result<Vec<Stored>> {
    let minute = at.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS;
    let until = until.min(minute + LIMIT_BUCKET_MS - 1);
    let sql = select!("series = ?1 AND at >= ?2 AND at <= ?3");
    readings.all(db, sql, &[&series, &minute, &until])
}

/// See [`pacer_ports::Views::open_limits`].
pub fn open(db: &Connection, readings: &mut Readings, now: UtcMs) -> Result<Vec<LimitReading>> {
    // From one window of a series to the next in the index, and one step more for the last
    // reading of each: a week can have tens of thousands of readings, and a `GROUP BY` went
    // past every one of them for each gate, each status and each look of a wait. Two
    // statements, as SQLite finds `(resets, series) > (?1, ?2)` by the first of the two only,
    // and goes past every reading of that window again.
    let same_end = "SELECT resets, series FROM reading WHERE resets = ?1 AND series > ?2 \
                    ORDER BY series LIMIT 1";
    let mut same_end = db.prepare_cached(same_end)?;
    let later_end = "SELECT resets, series FROM reading WHERE resets > ?1 \
                     ORDER BY resets, series LIMIT 1";
    let mut later_end = db.prepare_cached(later_end)?;
    let newest = "SELECT max(at) FROM reading WHERE resets = ?1 AND series = ?2 AND at <= ?3";
    let mut newest = db.prepare_cached(newest)?;
    let window = |row: &Row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
    let mut last: BTreeMap<(i64, UtcMs), i64> = BTreeMap::new();
    // Every end after `now`, of whatever series.
    let mut after = (now.0, i64::MAX);
    loop {
        let mut next = same_end.query_row([after.0, after.1], window).optional()?;
        if next.is_none() {
            next = later_end.query_row([after.0], window).optional()?;
        }
        let Some((resets, series)) = next else {
            break;
        };
        after = (resets, series);
        // None of it when all were said by a clock that is ahead.
        let at: Option<i64> = newest.query_row([resets, series, now.0], |row| row.get(0))?;
        if let Some(at) = at {
            let window = (series, UtcMs(resets).nearest_minute());
            let last = last.entry(window).or_insert(at);
            *last = at.max(*last);
        }
    }
    let mut account = db.prepare_cached("SELECT account FROM series WHERE id = ?1")?;
    let before = "SELECT max(at) FROM reading \
                  WHERE series = ?1 AND at < ?2 AND resets > ?3 AND resets >= ?4 AND resets < ?5";
    let mut before = db.prepare_cached(before)?;
    let mut open = Vec::with_capacity(last.len());
    for ((series, ends), at) in last {
        let account = account.query_row([series], |row| row.get(0))?;
        let mut at = Some(at);
        while let Some(last) = at {
            let copies = copies(db, readings, series, last, now.0)?;
            let mut settled = of_account(db, account, copies)?;
            settled.retain(|reading| reading.resets.map(UtcMs::nearest_minute) == Some(ends));
            if let Some(reading) = settled.pop() {
                open.push(reading);
                break;
            }
            // A better copy of that minute says that another window was open.
            let minute = last.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS;
            // All that is nearest to it.
            let (from, to) = (ends.0 - 30_000, ends.0 + 30_000);
            let of = params![series, minute, now.0, from, to];
            at = before.query_row(of, |row| row.get(0))?;
        }
    }
    open.sort_by_cached_key(|reading| (reading.series(), reading.resets));
    Ok(open)
}

/// When the first window ends of those that are open at `now`, of whatever series.
pub fn next_end(db: &Connection, now: UtcMs) -> Result<Option<UtcMs>> {
    let sql = "SELECT min(resets) FROM reading WHERE resets > ?1";
    let next: Option<i64> = db
        .prepare_cached(sql)?
        .query_row([now.0], |row| row.get(0))?;
    Ok(next.map(UtcMs))
}

/// See [`pacer_ports::Views::ended_limits`].
pub fn ended(
    db: &Connection,
    readings: &mut Readings,
    time: &Range<UtcMs>,
) -> Result<Vec<EndedLimit>> {
    // All that is nearest to them.
    let (from, to) = (
        time.start.0.saturating_sub(HALF_A_MINUTE),
        time.end.0.saturating_add(HALF_A_MINUTE),
    );
    // Of all there ever was, from the table as it lies: the index of the ends would have each
    // looked up there by itself.
    let sql = match time.start.0 {
        i64::MIN => {
            "SELECT n, series, resets, fraction FROM reading WHERE +resets >= ?1 AND +resets < ?2"
        }
        _ => "SELECT n, series, resets, fraction FROM reading WHERE resets >= ?1 AND resets < ?2",
    };
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query([from, to])?;
    let mut windows: HashMap<(i64, UtcMs), f64> = HashMap::new();
    let mut without = Vec::new();
    let mut add = |series: i64, resets: i64, used: f64| {
        let end = UtcMs(resets).nearest_minute();
        if time.contains(&end) {
            let highest = windows.entry((series, end)).or_insert(used);
            *highest = used.max(*highest);
        }
    };
    while let Some(row) = rows.next()? {
        match row.get(3)? {
            Some(used) => add(row.get(1)?, row.get(2)?, used),
            // It may say how much was used and how much is left.
            None => without.push(row.get::<_, i64>(0)?),
        }
    }
    for n in without {
        for stored in readings.all(db, select!("n = ?1"), &[&n])? {
            let used = stored.reading.amount.used_fraction();
            if let Some((used, resets)) = used.zip(stored.reading.resets) {
                add(stored.series, resets.0, used);
            }
        }
    }
    // Every source has a series of its own for one limit, and each session while nobody knows
    // whose it is.
    let mut limits: HashMap<i64, LimitId> = HashMap::new();
    let mut all: BTreeMap<(LimitId, UtcMs), f64> = BTreeMap::new();
    for ((series, end), used) in windows {
        let limit = match limits.entry(series) {
            Entry::Occupied(known) => known.get().clone(),
            Entry::Vacant(new) => new.insert(limit_of(db, series)?).clone(),
        };
        let highest = all.entry((limit, end)).or_insert(used);
        *highest = used.max(*highest);
    }
    let all = all.into_iter().map(|((limit, ended), highest)| EndedLimit {
        limit,
        ended,
        highest,
    });
    Ok(all.collect())
}

/// What [`limit_text`] was made of.
fn limit_of(db: &Connection, series: i64) -> Result<LimitId> {
    let mut select = db.prepare_cached("SELECT \"limit\" FROM series WHERE id = ?1")?;
    let text = texts::read(db, select.query_row([series], |row| row.get(0))?)?;
    let (provider, account, window, scope, scope_of) =
        serde_json::from_str(&text).map_err(|_| UNREADABLE)?;
    Ok(LimitId {
        provider,
        account,
        window,
        scope,
        scope_of,
    })
}

/// See [`pacer_ports::Views::limit_history`].
pub fn history(
    db: &Connection,
    readings: &mut Readings,
    limit: &LimitId,
    since: UtcMs,
) -> Result<Vec<LimitReading>> {
    within(db, readings, limit, &(since..UtcMs(i64::MAX)))
}

/// The same of a stretch of time, up to its end.
pub fn within(
    db: &Connection,
    readings: &mut Readings,
    limit: &LimitId,
    time: &Range<UtcMs>,
) -> Result<Vec<LimitReading>> {
    let Some(limit) = texts::find(db, &limit_text(limit))? else {
        return Ok(vec![]);
    };
    let mut select = db.prepare_cached("SELECT id, account FROM series WHERE \"limit\" = ?1")?;
    let mut rows = select.query([limit])?;
    let (mut account, mut history) = (0, Vec::new());
    while let Some(row) = rows.next()? {
        account = row.get(1)?; // the same for all of one limit
        let sql = select!("series = ?1 AND at >= ?2 AND at < ?3 ORDER BY at");
        let of: i64 = row.get(0)?;
        history.extend(readings.all(db, sql, &[&of, &time.start.0, &time.end.0])?);
    }
    of_account(db, account, history)
}

/// See [`pacer_ports::Views::limit_page`]. Read as [`history`] reads, and settled as one read of
/// whole minutes, so pages that follow each other are one read: a page ends with a minute.
pub fn page(
    db: &Connection,
    readings: &mut Readings,
    limit: &LimitId,
    time: &Range<UtcMs>,
    most: usize,
) -> Result<pacer_ports::Readings> {
    let mut page = pacer_ports::Readings::default();
    let Some(limit) = texts::find(db, &limit_text(limit))? else {
        return Ok(page);
    };
    let mut select = db.prepare_cached("SELECT id, account FROM series WHERE \"limit\" = ?1")?;
    let series = select.query_map([limit], |row| Ok((row.get(0)?, row.get(1)?)));
    let series: Vec<(i64, i64)> = series?.collect::<rusqlite::Result<_>>()?;
    let ids: Vec<i64> = series.iter().map(|(id, _)| *id).collect();
    let end = page_end(db, &ids, time, most)?;
    let until = end.unwrap_or(time.end.0);
    let (mut account, mut found) = (0, Vec::new());
    for (id, of) in series {
        account = of; // the same for all of one limit
        let sql = select!("series = ?1 AND at >= ?2 AND at < ?3 ORDER BY at");
        found.extend(readings.all(db, sql, &[&id, &time.start.0, &until])?);
    }
    page.readings = of_account(db, account, found)?;
    page.more_from = end.map(UtcMs);
    Ok(page)
}

/// Where a page of `most` stored readings of `series` from `time.start` on ends: the beginning
/// of the minute after its last one. None where that is all there is in `time`. From the index
/// alone, all of `series` at once in the order they were heard: a limit has a series for each
/// source, and a page of one says nothing of where the others are.
fn page_end(
    db: &Connection,
    series: &[i64],
    time: &Range<UtcMs>,
    most: usize,
) -> Result<Option<i64>> {
    let sql = "SELECT at FROM reading WHERE series = ?1 AND at >= ?2 AND at < ?3 ORDER BY at";
    // One statement for each: they are stepped side by side.
    let mut statements = Vec::with_capacity(series.len());
    for _ in series {
        statements.push(db.prepare(sql)?);
    }
    let mut each = Vec::with_capacity(series.len());
    for (statement, id) in statements.iter_mut().zip(series) {
        each.push(statement.query(params![id, time.start.0, time.end.0])?);
    }
    let mut heads = Vec::with_capacity(each.len());
    for rows in &mut each {
        heads.push(next(rows)?);
    }
    let (mut count, mut last) = (0, None);
    loop {
        let earliest = heads.iter().enumerate();
        let earliest = earliest.filter_map(|(place, at)| Some((place, (*at)?)));
        let Some((place, at)) = earliest.min_by_key(|(_, at)| *at) else {
            return Ok(None);
        };
        let minute = at.div_euclid(LIMIT_BUCKET_MS);
        if count >= most.max(1) && last != Some(minute) {
            return Ok(Some(minute * LIMIT_BUCKET_MS));
        }
        (count, last) = (count + 1, Some(minute));
        heads[place] = next(&mut each[place])?;
    }
}

/// When the next of `rows` was heard.
fn next(rows: &mut rusqlite::Rows) -> Result<Option<i64>> {
    Ok(rows.next()?.map(|row| row.get(0)).transpose()?)
}

/// See [`pacer_ports::Views::readings`].
pub fn between(
    db: &Connection,
    readings: &mut Readings,
    account: Option<&AccountId>,
    time: &Range<UtcMs>,
    most: usize,
) -> Result<pacer_ports::Readings> {
    let mut page = pacer_ports::Readings::default();
    let account = match account {
        Some(account) => match texts::find(db, account.as_str())? {
            Some(account) => account,
            None => return Ok(page),
        },
        None => 0,
    };
    let mut select = db.prepare_cached("SELECT id FROM series WHERE account = ?1")?;
    let series = select.query_map([account], |row| row.get(0))?;
    let series: HashSet<i64> = series.collect::<rusqlite::Result<_>>()?;
    // By time, and not one limit after the other: a limit can have a series for each
    // session, and a stretch of time has few readings beside those of one account.
    let sql = select!("at >= ?1 AND at < ?2 ORDER BY at");
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query([time.start.0, time.end.0])?;
    let mut found = Vec::<Stored>::new();
    while let Some(row) = rows.next()? {
        if !series.contains(&row.get(1)?) {
            continue;
        }
        let minute = |at: i64| at.div_euclid(LIMIT_BUCKET_MS);
        let at = row.get(4)?;
        let last = found.last().filter(|_| found.len() >= most);
        if last.is_some_and(|last| minute(last.reading.at.0) < minute(at)) {
            page.more_from = Some(UtcMs(at));
            break;
        }
        found.push(readings.read(db, row)?);
    }
    page.readings = of_account(db, account, found)?;
    Ok(page)
}

/// See [`pacer_ports::Views::limit_models`].
pub fn models(db: &Connection) -> Result<Vec<LimitModel>> {
    let sql = "SELECT provider, number, model FROM limit_model ORDER BY provider, number, model";
    let mut select = db.prepare_cached(sql)?;
    let found = select.query_map([], |row| {
        Ok(LimitModel {
            provider: ProviderId::new(row.get::<_, String>(0)?),
            number: row.get(1)?,
            model: row.get(2)?,
        })
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// The readings to answer with, of rows whose account is known from their series.
fn of_account(db: &Connection, account: i64, rows: Vec<Stored>) -> Result<Vec<LimitReading>> {
    let account = match account {
        0 => None,
        id => Some(AccountId::new(texts::read(db, id)?)),
    };
    let readings = rows.into_iter().map(|row| LimitReading {
        linked: account.is_some() && row.reading.account.is_none(),
        account: account.clone(),
        ..row.reading
    });
    Ok(settle_limits(readings, &AccountLinks::default()))
}
