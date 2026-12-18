//! What facts say that others say too, stored once.
//!
//! A request has some twenty fields besides its numbers: the machine, the session,
//! the model, the folder, the agent's version and whatever the provider adds. Few of
//! them change from one request to the next. Each field is a text like
//! `"client":"2.1.352"`, and all of them together are a list of numbers of texts,
//! stored once as well. So a request refers to everything it says by one number, and a
//! field that a later Pacer adds to a fact needs no change here.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::error::{Result, UNREADABLE};
use crate::texts::{self, REMEMBERED, Texts};

/// What a fact says besides what has a column of its own.
pub struct Said {
    pub id: i64,
    /// What is different in nearly every fact that says it, as JSON.
    pub rest: Option<String>,
}

/// Numbers for lists of fields, made as needed.
#[derive(Default)]
pub struct Lists {
    ids: HashMap<Vec<u8>, i64>,
}

impl Lists {
    /// `columns` are the fields with a column of their own. `varies` differ in nearly
    /// every fact, and so does any number that a provider adds to one (its name has a
    /// dot): how long an answer took, say.
    pub fn say(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        fact: &impl Serialize,
        columns: &[&str],
        varies: &[&str],
    ) -> Result<Said> {
        let Value::Object(fields) = serde_json::to_value(fact)? else {
            return Err(UNREADABLE);
        };
        let (mut parts, mut rest) = (Vec::new(), Map::new());
        for (name, value) in fields {
            if columns.contains(&name.as_str()) {
                continue;
            }
            if varies.contains(&name.as_str()) || value.is_number() && name.contains('.') {
                rest.insert(name, value);
                continue;
            }
            let part = format!("{}:{value}", Value::from(name));
            push(&mut parts, texts.id(db, &part)?);
        }
        let rest = (!rest.is_empty()).then(|| Value::from(rest).to_string());
        Ok(Said {
            id: self.id(db, parts)?,
            rest,
        })
    }

    fn id(&mut self, db: &Connection, parts: Vec<u8>) -> Result<i64> {
        if let Some(id) = self.ids.get(&parts) {
            return Ok(*id);
        }
        let mut find = db.prepare_cached("SELECT id FROM said WHERE parts = ?1")?;
        let id = match find.query_row([&parts], |row| row.get(0)).optional()? {
            Some(id) => id,
            None => texts::insert(db, "INSERT INTO said (parts) VALUES (?1)", [&parts])?,
        };
        if self.ids.len() >= REMEMBERED {
            self.ids.clear();
        }
        self.ids.insert(parts, id);
        Ok(id)
    }
}

/// The fact again, from the list it refers to, its `rest` and `more`: fields, each with
/// a comma in front, for what has a column and cannot be left out.
pub fn read<T: DeserializeOwned>(
    db: &Connection,
    said: i64,
    rest: Option<&str>,
    more: &str,
) -> Result<T> {
    let mut list = db.prepare_cached("SELECT parts FROM said WHERE id = ?1")?;
    let parts: Vec<u8> = list.query_row([said], |row| row.get(0))?;
    let mut json = String::from("{");
    let mut parts = parts.as_slice();
    while !parts.is_empty() {
        if json.len() > 1 {
            json.push(',');
        }
        json.push_str(&texts::read(db, pull(&mut parts)?)?);
    }
    if let Some(rest) = rest {
        let fields = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}'));
        json.push(',');
        json.push_str(fields.ok_or(UNREADABLE)?);
    }
    json.push_str(more);
    json.push('}');
    Ok(serde_json::from_str(&json)?)
}

/// Seven bits to a byte, the lowest first; the top one says that more follow.
fn push(list: &mut Vec<u8>, id: i64) {
    let mut id = id.unsigned_abs();
    while id >= 0x80 {
        list.push(id as u8 | 0x80);
        id >>= 7;
    }
    list.push(id as u8);
}

fn pull(list: &mut &[u8]) -> Result<i64> {
    let mut id = 0;
    for shift in (0..63).step_by(7) {
        let (byte, others) = list.split_first().ok_or(UNREADABLE)?;
        *list = others;
        id |= i64::from(byte & 0x7f) << shift;
        if *byte < 0x80 {
            return Ok(id);
        }
    }
    Err(UNREADABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_any_size_come_back() {
        let ids = [0, 1, 127, 128, 16_383, 16_384, 1 << 40, i64::MAX >> 1];
        let mut list = Vec::new();
        ids.iter().for_each(|id| push(&mut list, *id));
        let mut rest = list.as_slice();
        for id in ids {
            assert_eq!(pull(&mut rest).unwrap(), id);
        }
        assert!(rest.is_empty());
        assert!(pull(&mut &[0x80][..]).is_err()); // cut off
    }
}
