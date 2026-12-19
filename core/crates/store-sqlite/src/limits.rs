//! Readings of limits as rows, each in the series it is now known to belong to.
//!
//! A reading that names no account is about the one its session or login had at that
//! moment, and one session can have several over time. So which series such a reading is
//! in is kept for each one, and changes when a link is learned. The latest of every
//! series is then one step in an index for each, however many readings there are.

use std::collections::HashMap;

use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Fact, LIMIT_BUCKET_MS, LimitId, LimitReading, SessionId,
    UtcMs, settle_limits,
};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params};

use crate::counting::Writing;
use crate::error::{Result, UNREADABLE};
use crate::{owners, pack, said, texts};

/// The fields of a reading with a column of their own, by their names in a record.
const COLUMNS: [&str; 4] = ["at", "session", "fraction", "resets"];
const VARIES: [&str; 3] = ["used", "left", "starts"];
/// How many different things said to remember.
const REMEMBERED: usize = 2_000;

macro_rules! select {
    ($which:literal) => {
        concat!(
            "SELECT n, series, said, session, at, fraction, resets, rest FROM reading WHERE ",
            $which
        )
    };
}

pub struct Stored {
    pub n: i64,
    series: i64,
    pub reading: LimitReading,
}

/// What was read and written lately.
#[derive(Default)]
pub struct Readings {
    said: HashMap<i64, LimitReading>,
    series: HashMap<String, i64>,
}

impl Readings {
    fn all(&mut self, db: &Connection, sql: &str, values: &[&dyn ToSql]) -> Result<Vec<Stored>> {
        let mut select = db.prepare_cached(sql)?;
        let mut rows = select.query(values)?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            all.push(self.read(db, row)?);
        }
        Ok(all)
    }

    /// Those that changed after `n`, in that order.
    pub fn after(&mut self, db: &Connection, n: i64, limit: i64) -> Result<Vec<Stored>> {
        self.all(db, select!("n > ?1 ORDER BY n LIMIT ?2"), &[&n, &limit])
    }

    fn read(&mut self, db: &Connection, row: &Row) -> Result<Stored> {
        let said: i64 = row.get(2)?;
        let rest: Option<String> = row.get(7)?;
        let mut reading = match (&rest, self.said.get(&said)) {
            (None, Some(reading)) => reading.clone(),
            _ => said::read::<LimitReading>(db, said, rest.as_deref(), ",\"at\":0")?,
        };
        if rest.is_none() && !self.said.contains_key(&said) {
            if self.said.len() >= REMEMBERED {
                self.said.clear();
            }
            self.said.insert(said, reading.clone());
        }
        reading.session = match row.get(3)? {
            0 => None,
            id => Some(SessionId::new(texts::read(db, id)?)),
        };
        reading.at = UtcMs(row.get(4)?);
        reading.amount.fraction = row.get(5)?;
        reading.resets = row.get::<_, Option<i64>>(6)?.map(UtcMs);
        Ok(Stored {
            n: row.get(0)?,
            series: row.get(1)?,
            reading,
        })
    }
}

impl Writing<'_> {
    /// Stores a reading, or makes one of it and the copy that is there. Says whether
    /// that changed anything.
    pub fn reading(&mut self, new: LimitReading) -> Result<bool> {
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
        let mut kept = new.clone();
        for stored in same_hash {
            let old = Fact::from(stored.reading);
            if old.key() != key {
                continue;
            }
            kept = old.clone().merge(new);
            if kept == old {
                self.done.unchanged += 1;
                return Ok(false);
            }
            let mut delete = self.db.prepare_cached("DELETE FROM reading WHERE n = ?1")?;
            delete.execute([stored.n])?;
            self.done.improved += 1;
            return self.insert_reading(hash, kept);
        }
        self.done.added += 1;
        self.insert_reading(hash, kept)
    }

    fn insert_reading(&mut self, hash: i64, fact: Fact) -> Result<bool> {
        let Fact::Limit(reading) = fact else {
            return Err(UNREADABLE);
        };
        let n = self.next();
        let series = self.series_of(&reading)?;
        let (texts, lists) = (&mut self.memory.texts, &mut self.memory.lists);
        let said = lists.say(self.db, texts, &reading, &COLUMNS, &VARIES)?;
        let session = reading.session.as_ref().map(SessionId::as_str);
        let session = texts.id_or_none(self.db, session)?;
        let resets = reading.resets.map(|at| at.0);
        let mut insert = self.db.prepare_cached(
            "INSERT INTO reading VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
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
            reading.account.is_none(),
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
    /// stored. Only those it can be about are looked at.
    pub fn move_readings(&mut self, link: &AccountLink) -> Result<()> {
        let reach = owners::reach(self.db, link)?;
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
        for stored in found {
            let series = self.series_of(&stored.reading)?;
            if series != stored.series {
                let mut update = self
                    .db
                    .prepare_cached("UPDATE reading SET series = ?2 WHERE n = ?1")?;
                update.execute([stored.n, series])?;
            }
        }
        Ok(())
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
    let (mut readings, mut latest) = (Readings::default(), Vec::new());
    while let Some(row) = rows.next()? {
        // A series can be empty, when all its readings found another account.
        let Some(at) = row.get::<_, Option<i64>>(2)? else {
            continue;
        };
        // Every copy of the last one: those of the same minute are one reading.
        let minute = at.div_euclid(LIMIT_BUCKET_MS) * LIMIT_BUCKET_MS;
        let sql = select!("series = ?1 AND at >= ?2 AND at <= ?3");
        let copies = readings.all(db, sql, &[&row.get::<_, i64>(0)?, &minute, &at])?;
        latest.extend(of_account(db, row.get(1)?, copies)?.pop());
    }
    Ok(latest)
}

/// See [`pacer_ports::Views::limit_history`].
pub fn history(db: &Connection, limit: &LimitId, since: UtcMs) -> Result<Vec<LimitReading>> {
    let Some(limit) = texts::find(db, &limit_text(limit))? else {
        return Ok(vec![]);
    };
    let mut select = db.prepare_cached("SELECT id, account FROM series WHERE \"limit\" = ?1")?;
    let mut rows = select.query([limit])?;
    let (mut readings, mut account, mut history) = (Readings::default(), 0, Vec::new());
    while let Some(row) = rows.next()? {
        account = row.get(1)?; // the same for all of one limit
        let sql = select!("series = ?1 AND at >= ?2 ORDER BY at");
        history.extend(readings.all(db, sql, &[&row.get::<_, i64>(0)?, &since.0])?);
    }
    of_account(db, account, history)
}

/// The readings to answer with, of rows whose account is known from their series.
fn of_account(db: &Connection, account: i64, rows: Vec<Stored>) -> Result<Vec<LimitReading>> {
    let account = match account {
        0 => None,
        id => Some(AccountId::new(texts::read(db, id)?)),
    };
    let readings = rows.into_iter().map(|row| LimitReading {
        account: account.clone(),
        ..row.reading
    });
    Ok(settle_limits(readings, &AccountLinks::default()))
}
