//! Facts there are few of, and settings: kept as the JSON they are exported as.

use pacer_domain::{AccountLink, Fact, Record, SettingChange, SettingScope, UtcMs};
use rusqlite::{Connection, Row, params};
use serde::de::DeserializeOwned;

use crate::error::{Result, UNREADABLE};
use crate::texts::{self, Texts};
use crate::{pack, subject};

/// A fact, its number, and when it counts from: its own date, unless a clock was wrong
/// (clock.rs).
pub struct Stored<T> {
    pub n: i64,
    pub at: UtcMs,
    pub fact: T,
}

impl Stored<AccountLink> {
    pub fn link(self) -> AccountLink {
        let at = self.at;
        AccountLink { at, ..self.fact }
    }
}

/// What [`keep`] did with one.
pub enum Kept {
    New,
    /// In place of `old`, which was change `n`.
    Better {
        n: i64,
        /// When it counts from.
        at: UtcMs,
        old: Box<Record>,
        new: Box<Record>,
    },
    /// It said nothing new.
    Same,
}

const SETTING: &str = "setting";

/// Stores a fact as change `n`, or makes one of it and the copy that is there.
pub fn keep(db: &Connection, texts: &mut Texts, n: i64, record: &Record) -> Result<Kept> {
    let key = key(record);
    let hash = pack::hash(&key);
    let sql = "SELECT n, kind, body, at FROM record WHERE hash = ?1";
    let mut same_hash = db.prepare_cached(sql)?;
    let mut rows = same_hash.query([hash])?;
    while let Some(row) = rows.next()? {
        let old = read(row, 1)?;
        if self::key(&old) == key {
            let merged = merge(old.clone(), record.clone());
            if merged == old {
                return Ok(Kept::Same);
            }
            let (old_n, counts_from) = (row.get(0)?, UtcMs(row.get(3)?));
            db.prepare_cached("DELETE FROM record WHERE n = ?1")?
                .execute([old_n])?;
            insert(db, texts, n, hash, &merged)?;
            let put_back = at(&merged) == at(&old) && counts_from != at(&old);
            if put_back {
                let sql = "UPDATE record SET at = ?2 WHERE n = ?1";
                db.prepare_cached(sql)?.execute([n, counts_from.0])?;
            }
            return Ok(Kept::Better {
                n: old_n,
                at: if put_back { counts_from } else { at(&merged) },
                old: Box::new(old),
                new: Box::new(merged),
            });
        }
    }
    insert(db, texts, n, hash, record)?;
    Ok(Kept::New)
}

fn key(record: &Record) -> String {
    match record {
        Record::Fact(fact) => fact.key().to_string(),
        Record::Setting(change) => change.slot().to_string(),
        Record::Unknown(_) => String::new(), // never stored
    }
}

pub fn at(record: &Record) -> UtcMs {
    match record {
        Record::Fact(fact) => fact.at(),
        Record::Setting(change) => change.at,
        Record::Unknown(_) => UtcMs(0), // never stored
    }
}

fn merge(old: Record, new: Record) -> Record {
    match (old, new) {
        (Record::Fact(old), Record::Fact(new)) => Record::Fact(old.merge(new)),
        (Record::Setting(old), Record::Setting(new)) => Record::Setting(old.merge(new)),
        (old, _) => old,
    }
}

fn insert(db: &Connection, texts: &mut Texts, n: i64, hash: i64, record: &Record) -> Result<()> {
    // Of what is stored, not of the copy that came: whether a total has a subject
    // depends on which of the two was kept.
    let about = match record {
        Record::Fact(fact) => subject::of(fact),
        _ => None,
    };
    let about = texts.id_or_none(db, about.as_deref())?;
    let (kind, at, body) = match record {
        Record::Fact(fact) => (fact.kind(), fact.at(), serde_json::to_string(fact)?),
        Record::Setting(change) => (SETTING, change.at, serde_json::to_string(change)?),
        Record::Unknown(_) => return Err(UNREADABLE),
    };
    let mut insert = db.prepare_cached("INSERT INTO record VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    insert.execute(params![n, hash, kind, about, at.0, body])?;
    Ok(())
}

/// The record whose kind is in column `from` and whose body is in the one after it.
fn read(row: &Row, from: usize) -> Result<Record> {
    fn fact<T: DeserializeOwned + Into<Fact>>(body: &str) -> Result<Record> {
        Ok(Record::Fact(serde_json::from_str::<T>(body)?.into()))
    }
    let text = |column| row.get_ref(column)?.as_str().map_err(rusqlite::Error::from);
    let body = text(from + 1)?;
    match text(from)? {
        "session" => fact::<pacer_domain::SessionEvent>(body),
        "folder" => fact::<pacer_domain::FolderObservation>(body),
        "account" => fact::<pacer_domain::AccountLink>(body),
        "total" => fact::<pacer_domain::UsageTotal>(body),
        "error" => fact::<pacer_domain::ProviderError>(body),
        "machine" => fact::<pacer_domain::MachineObservation>(body),
        SETTING => Ok(Record::Setting(serde_json::from_str(body)?)),
        _ => Err(UNREADABLE),
    }
}

/// Those that changed after `n`, in that order.
pub fn after(db: &Connection, n: i64, limit: i64) -> Result<Vec<(i64, Record)>> {
    let sql = "SELECT n, kind, body FROM record WHERE n > ?1 ORDER BY n LIMIT ?2";
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query([n, limit])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push((row.get(0)?, read(row, 1)?));
    }
    Ok(all)
}

/// Every fact of a kind from `since` on, sorted by time and then by key.
pub fn of_kind<T: DeserializeOwned + Into<Fact> + Clone>(
    db: &Connection,
    kind: &str,
    since: i64,
) -> Result<Vec<Stored<T>>> {
    let sql = "SELECT n, at, body FROM record WHERE kind = ?1 AND at >= ?2";
    let mut facts = Vec::new();
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params![kind, since])?;
    while let Some(row) = rows.next()? {
        let one: Stored<T> = stored(row)?;
        facts.push((one.fact.clone().into().key(), one));
    }
    facts.sort_by(|(a, one), (b, other)| (one.at, a).cmp(&(other.at, b)));
    Ok(facts.into_iter().map(|(_, one)| one).collect())
}

/// Of a row that begins with its number, its date and its body.
fn stored<T: DeserializeOwned>(row: &Row) -> Result<Stored<T>> {
    let body = row.get_ref(2)?.as_str().map_err(rusqlite::Error::from)?;
    Ok(Stored {
        n: row.get(0)?,
        at: UtcMs(row.get(1)?),
        fact: serde_json::from_str(body)?,
    })
}

/// Every fact of a kind about one subject, the oldest first.
pub fn about<T: DeserializeOwned>(
    db: &Connection,
    kind: &str,
    subject: &str,
) -> Result<Vec<Stored<T>>> {
    let Some(about) = texts::find(db, subject)? else {
        return Ok(vec![]);
    };
    let sql =
        "SELECT n, at, body FROM record WHERE about = ?1 AND kind = ?2 AND about <> 0 ORDER BY at";
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params![about, kind])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(stored(row)?);
    }
    Ok(all)
}

/// The value set at exactly this scope. By the hash that [`keep`] finds it by: a daemon asks for
/// one or another every second or two, and read all of them, some tens, to find it.
pub fn setting(db: &Connection, key: &str, scope: &SettingScope) -> Result<Option<SettingChange>> {
    let hash = pack::hash(SettingChange::slot_of(key, scope).as_str());
    let sql = "SELECT body FROM record WHERE hash = ?1 AND kind = ?2";
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params![hash, SETTING])?;
    while let Some(row) = rows.next()? {
        let change = setting_in(row)?;
        if change.key == key && change.scope == *scope {
            return Ok(Some(change));
        }
    }
    Ok(None)
}

fn setting_in(row: &Row) -> Result<SettingChange> {
    let body = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
    Ok(serde_json::from_str(body)?)
}

pub fn settings(db: &Connection) -> Result<Vec<SettingChange>> {
    let mut select = db.prepare_cached("SELECT body FROM record WHERE kind = ?1")?;
    let mut rows = select.query([SETTING])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        all.push(setting_in(row)?);
    }
    all.sort_by_cached_key(SettingChange::slot);
    Ok(all)
}
