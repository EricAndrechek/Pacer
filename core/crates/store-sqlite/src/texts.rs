//! Every text that repeats is stored once and named by a number.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, ToSql, params_from_iter};

use crate::error::Result;
use crate::pack::{Packed, Unpacked};

/// What a writer remembers of the store, in this many entries at most. A cache that is
/// full is emptied: what is needed now is soon in it again.
pub const REMEMBERED: usize = 20_000;
/// The same for whole facts, which take a kilobyte each. Facts that are read one after
/// the other say nearly the same, so a few do.
pub const REMEMBERED_FACTS: usize = 1_000;

/// Numbers for texts, made as needed.
#[derive(Default)]
pub struct Texts {
    ids: HashMap<String, i64>,
}

impl Texts {
    pub fn id(&mut self, db: &Connection, text: &str) -> Result<i64> {
        if let Some(id) = self.ids.get(text) {
            return Ok(*id);
        }
        let id = match find(db, text)? {
            Some(id) => id,
            None => insert(
                db,
                "INSERT INTO text (text) VALUES (?1)",
                [Packed::new(text)],
            )?,
        };
        if self.ids.len() >= REMEMBERED {
            self.ids.clear();
        }
        self.ids.insert(text.to_owned(), id);
        Ok(id)
    }

    /// 0 for none.
    pub fn id_or_none(&mut self, db: &Connection, text: Option<&str>) -> Result<i64> {
        text.map_or(Ok(0), |text| self.id(db, text))
    }
}

pub fn find(db: &Connection, text: &str) -> Result<Option<i64>> {
    let mut find = db.prepare_cached("SELECT id FROM text WHERE text = ?1")?;
    Ok(find
        .query_row([Packed::new(text)], |row| row.get(0))
        .optional()?)
}

pub fn read(db: &Connection, id: i64) -> Result<String> {
    let mut read = db.prepare_cached("SELECT text FROM text WHERE id = ?1")?;
    let Unpacked(text) = read.query_row([id], |row| row.get(0))?;
    Ok(text)
}

/// Adds a row and returns its number.
pub fn insert<V: ToSql>(
    db: &Connection,
    sql: &str,
    values: impl IntoIterator<Item = V>,
) -> Result<i64> {
    db.prepare_cached(sql)?.execute(params_from_iter(values))?;
    Ok(db.last_insert_rowid())
}
