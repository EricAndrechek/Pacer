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
use crate::number;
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
            let part = field(&name, &value);
            number::push(&mut parts, texts.id(db, &part)?.cast_unsigned());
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

/// A field as a text of the list.
pub fn field(name: &str, value: &Value) -> String {
    format!("{}:{value}", Value::from(name))
}

/// The numbers of the texts in the list.
pub fn parts(db: &Connection, said: i64) -> Result<Vec<i64>> {
    let mut list = db.prepare_cached("SELECT parts FROM said WHERE id = ?1")?;
    let parts: Vec<u8> = list.query_row([said], |row| row.get(0))?;
    let (mut parts, mut numbers) = (parts.as_slice(), Vec::new());
    while !parts.is_empty() {
        numbers.push(number::pull(&mut parts)?.cast_signed());
    }
    Ok(numbers)
}

/// The fact again, from the list it refers to, its `rest` and `more`: fields, each with
/// a comma in front, for what has a column and cannot be left out.
pub fn read<T: DeserializeOwned>(
    db: &Connection,
    said: i64,
    rest: Option<&str>,
    more: &str,
) -> Result<T> {
    let mut json = String::from("{");
    for part in parts(db, said)? {
        if json.len() > 1 {
            json.push(',');
        }
        json.push_str(&texts::read(db, part)?);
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
