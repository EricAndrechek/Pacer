//! Facts there are few of, and settings: kept as the JSON they are exported as.

use pacer_domain::{Fact, Record, SettingChange, SettingScope};
use rusqlite::{Connection, Row, params};
use serde::de::DeserializeOwned;

use crate::error::{Result, UNREADABLE};
use crate::texts::{self, Texts};
use crate::{pack, subject};

/// What [`keep`] did with one.
pub enum Kept {
    New,
    /// In place of `old`, which was change `n`.
    Better {
        n: i64,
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
    let mut same_hash = db.prepare_cached("SELECT n, kind, body FROM record WHERE hash = ?1")?;
    let mut rows = same_hash.query([hash])?;
    while let Some(row) = rows.next()? {
        let old = read(row, 1)?;
        if self::key(&old) == key {
            let merged = merge(old.clone(), record.clone());
            if merged == old {
                return Ok(Kept::Same);
            }
            let old_n = row.get(0)?;
            db.prepare_cached("DELETE FROM record WHERE n = ?1")?
                .execute([old_n])?;
            insert(db, texts, n, hash, &merged)?;
            return Ok(Kept::Better {
                n: old_n,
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
) -> Result<Vec<T>> {
    let sql = "SELECT at, body FROM record WHERE kind = ?1 AND at >= ?2";
    let mut facts = Vec::new();
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params![kind, since])?;
    while let Some(row) = rows.next()? {
        let at: i64 = row.get(0)?;
        let fact: T =
            serde_json::from_str(row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?)?;
        let key = fact.clone().into().key();
        facts.push((at, key, fact));
    }
    facts.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Ok(facts.into_iter().map(|(_, _, fact)| fact).collect())
}

/// Every fact of a kind about one subject, the oldest first, with its number.
pub fn about<T: DeserializeOwned>(
    db: &Connection,
    kind: &str,
    subject: &str,
) -> Result<Vec<(i64, T)>> {
    let Some(about) = texts::find(db, subject)? else {
        return Ok(vec![]);
    };
    let sql =
        "SELECT n, body FROM record WHERE about = ?1 AND kind = ?2 AND about <> 0 ORDER BY at";
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params![about, kind])?;
    let mut all = Vec::new();
    while let Some(row) = rows.next()? {
        let body = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        all.push((row.get(0)?, serde_json::from_str(body)?));
    }
    Ok(all)
}

/// The value set at exactly this scope.
pub fn setting(db: &Connection, key: &str, scope: &SettingScope) -> Result<Option<SettingChange>> {
    // Settings are few: tens, and read when a program starts.
    let mut select = db.prepare_cached("SELECT body FROM record WHERE kind = ?1")?;
    let mut rows = select.query([SETTING])?;
    while let Some(row) = rows.next()? {
        let body = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        let change: SettingChange = serde_json::from_str(body)?;
        if change.key == key && change.scope == *scope {
            return Ok(Some(change));
        }
    }
    Ok(None)
}
