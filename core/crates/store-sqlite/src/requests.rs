//! Requests as rows, and rows as the requests they were.

use std::collections::HashMap;

use pacer_domain::{Request, RequestId, Tokens, TurnId, UtcMs, settle};
use rusqlite::{Connection, Row, params, params_from_iter};
use serde_json::Value;

use crate::error::{Result, UNREADABLE};
use crate::pack::{Packed, Unpacked};
use crate::said::{self, Lists, Said};
use crate::texts::{self, REMEMBERED, REMEMBERED_FACTS, Texts};

/// The fields of a request with a column of their own, by their names in a record.
const COLUMNS: [&str; 12] = [
    "at",
    "request",
    "message",
    "local",
    "turn",
    "in",
    "out",
    "cache_read",
    "cache_5m",
    "cache_1h",
    "in_mixed",
    "thinking",
];
const VARIES: [&str; 2] = ["part", "cost"];

macro_rules! select {
    ($which:literal) => {
        concat!(
            "SELECT n, used, settled, said, at, request, message, turn, input, output, \
             cache_read, cache_5m, cache_1h, mixed, thinking, rest FROM request WHERE ",
            $which
        )
    };
}

/// A request as it is stored, and where it is counted.
#[derive(Debug, Clone)]
pub struct Stored {
    pub n: i64,
    /// The row of `usage`. `None` when another copy is counted instead.
    pub used: Option<i64>,
    /// Set when it is counted together with another copy ([`pacer_domain::settle`]):
    /// the time of what is counted.
    pub settled: Option<i64>,
    pub request: Request,
}

pub fn same_key(one: &Request, other: &Request) -> bool {
    one.provider == other.provider
        && one.id == other.id
        && (!one.id.is_local() || one.writer == other.writer)
}

/// Whether [`pacer_domain::settle`] must see them together ([`Request::group`]).
fn same_group(one: &Request, other: &Request) -> bool {
    match (one.id.request(), other.id.request()) {
        (Some(id), Some(other_id)) => id == other_id && one.provider == other.provider,
        _ => same_key(one, other),
    }
}

/// The id this machine made for a request that the provider gave none.
fn local_id(request: &Request) -> Option<String> {
    if !request.id.is_local() {
        return None;
    }
    match serde_json::to_value(&request.id)
        .ok()?
        .get_mut("local")?
        .take()
    {
        Value::String(local) => Some(local),
        _ => None,
    }
}

/// Where the index keeps every copy of `request`.
pub fn group(request: &Request) -> i64 {
    match request.id.request() {
        Some(id) => Packed::new(id).place(),
        None => Packed::new(&local_id(request).unwrap_or_default()).place(),
    }
}

/// Writes requests, and remembers what the last ones said.
#[derive(Default)]
pub struct Writer {
    /// What each combination of repeating fields is stored as.
    said: HashMap<Vec<u8>, i64>,
    key: Vec<u8>,
}

impl Writer {
    pub fn insert(
        &mut self,
        db: &Connection,
        (texts, lists): (&mut Texts, &mut Lists),
        stored: &Stored,
    ) -> Result<()> {
        let Stored {
            n,
            used,
            settled,
            request,
        } = stored;
        let Said { id: said, rest } = self.say(db, texts, lists, request)?;
        let local = local_id(request);
        let id = request.id.request();
        let message = request.id.message().or(local.as_deref());
        let turn = request.turn.as_ref().map(TurnId::as_str);
        let turn = texts.id_or_none(db, turn)?;
        let count = |tokens: Option<u64>| tokens.map(u64::cast_signed);
        let Tokens {
            input,
            output,
            cache_read,
            cache_write_5m,
            cache_write_1h,
            input_mixed,
            thinking,
        } = request.tokens;
        db.prepare_cached(
            "INSERT INTO request VALUES \
             (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )?
        .execute(params![
            n,
            group(request),
            used,
            settled,
            said,
            request.at.0,
            id.map(Packed::new),
            message.map(Packed::new),
            turn,
            count(input),
            count(output),
            count(cache_read),
            count(cache_write_5m),
            count(cache_write_1h),
            count(input_mixed),
            count(thinking),
            rest,
        ])?;
        Ok(())
    }

    fn say(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        lists: &mut Lists,
        request: &Request,
    ) -> Result<Said> {
        let repeats = repeating(request, &mut self.key)?;
        if repeats && let Some(id) = self.said.get(&self.key) {
            return Ok(Said {
                id: *id,
                rest: None,
            });
        }
        let said = lists.say(db, texts, request, &COLUMNS, &VARIES)?;
        if repeats && said.rest.is_none() {
            if self.said.len() >= REMEMBERED_FACTS {
                self.said.clear();
            }
            self.said.insert(self.key.clone(), said.id);
        }
        Ok(said)
    }
}

/// Writes every field without a column to `key`, which is much quicker than making
/// JSON of the request, and says whether nothing in it can differ each time.
fn repeating(request: &Request, key: &mut Vec<u8>) -> Result<bool> {
    // Names every field, so that a new one cannot be forgotten here.
    let Request {
        provider,
        writer,
        other_writers,
        at: _,
        id,
        session,
        turn: _,
        model,
        folder,
        login,
        client,
        finished,
        tokens: _,
        speed,
        region,
        cost,
        extras,
    } = request;
    key.clear();
    let mut add = |text: Option<&str>| {
        let length = text.map_or(0, |text| text.len() as u32 + 1);
        key.extend(length.to_le_bytes());
        key.extend(text.unwrap_or_default().as_bytes());
    };
    add(Some(provider.as_str()));
    add(Some(writer.as_str()));
    other_writers
        .iter()
        .for_each(|writer| add(Some(writer.as_str())));
    add(None);
    add(session.as_ref().map(|id| id.as_str()));
    add(model.as_ref().map(|id| id.as_str()));
    add(folder.as_deref());
    add(login.as_ref().map(|id| id.as_str()));
    add(client.as_deref());
    add(speed.as_deref());
    add(region.as_deref());
    key.push(u8::from(*finished));
    serde_json::to_writer(&mut *key, extras)?;
    // Only a request of several parts is another than its ids alone make.
    let whole = id
        .request()
        .is_none_or(|request| *id == RequestId::new(request, id.message().map(str::to_owned)));
    Ok(whole && cost.is_none())
}

/// Reads requests, and remembers what the last ones said.
#[derive(Default)]
pub struct Reader {
    said: HashMap<i64, Request>,
    turns: HashMap<i64, TurnId>,
}

impl Reader {
    /// Every stored copy of `request`.
    pub fn copies(&mut self, db: &Connection, request: &Request) -> Result<Vec<Stored>> {
        let mut copies = self.all(db, select!("grp = ?1"), &[group(request)])?;
        copies.retain(|stored| same_group(&stored.request, request));
        Ok(copies)
    }

    /// Those that changed after `n`, in that order.
    pub fn after(&mut self, db: &Connection, n: i64, limit: i64) -> Result<Vec<Stored>> {
        self.all(db, select!("n > ?1 ORDER BY n LIMIT ?2"), &[n, limit])
    }

    /// What is counted in a row of `usage`, from after `n` on and in that order: each
    /// request as [`settle`] makes it.
    pub fn counted_in(
        &mut self,
        db: &Connection,
        used: i64,
        n: i64,
        limit: i64,
    ) -> Result<Vec<Stored>> {
        let sql = select!("used = ?1 AND n > ?2 ORDER BY n LIMIT ?3");
        let mut counted = self.all(db, sql, &[used, n, limit])?;
        for stored in &mut counted {
            if stored.settled.is_some() {
                let copies = self.copies(db, &stored.request)?;
                let settled = settle(copies.into_iter().map(|copy| copy.request).collect());
                let same = settled.into_iter().find(|one| one.id == stored.request.id);
                stored.request = same.ok_or(UNREADABLE)?;
            }
        }
        Ok(counted)
    }

    fn all(&mut self, db: &Connection, sql: &str, values: &[i64]) -> Result<Vec<Stored>> {
        let mut select = db.prepare_cached(sql)?;
        let mut rows = select.query(params_from_iter(values))?;
        let mut all = Vec::new();
        while let Some(row) = rows.next()? {
            all.push(self.read(db, row)?);
        }
        Ok(all)
    }

    fn read(&mut self, db: &Connection, row: &Row) -> Result<Stored> {
        let (said, at): (i64, i64) = (row.get(3)?, row.get(4)?);
        let text = |column| -> Result<Option<String>> {
            let text: Option<Unpacked> = row.get(column)?;
            Ok(text.map(|Unpacked(text)| text))
        };
        let id = match (text(5)?, text(6)?) {
            (Some(request), message) => RequestId::new(request, message),
            (None, local) => RequestId::local(local.ok_or(UNREADABLE)?),
        };
        let rest: Option<String> = row.get(15)?;
        let mut request = match rest {
            None => {
                let mut request = self.said(db, said)?;
                request.id = id;
                request
            }
            Some(rest) => {
                // Its id may have a part, which only the JSON can give it.
                let id = serde_json::to_string(&id)?;
                let id = id.trim_start_matches('{').trim_end_matches('}');
                said::read(db, said, Some(&rest), &format!(",\"at\":0,{id}"))?
            }
        };
        let count = |column| -> Result<Option<u64>> {
            let count: Option<i64> = row.get(column)?;
            Ok(count.map(i64::cast_unsigned))
        };
        request.at = UtcMs(at);
        request.turn = self.turn(db, row.get(7)?)?;
        request.tokens = Tokens {
            input: count(8)?,
            output: count(9)?,
            cache_read: count(10)?,
            cache_write_5m: count(11)?,
            cache_write_1h: count(12)?,
            input_mixed: count(13)?,
            thinking: count(14)?,
        };
        Ok(Stored {
            n: row.get(0)?,
            used: row.get(1)?,
            settled: row.get(2)?,
            request,
        })
    }

    /// A request that says what `said` does and has no numbers yet.
    fn said(&mut self, db: &Connection, said: i64) -> Result<Request> {
        if let Some(request) = self.said.get(&said) {
            return Ok(request.clone());
        }
        let request: Request = said::read(db, said, None, ",\"at\":0,\"local\":\"-\"")?;
        if self.said.len() >= REMEMBERED_FACTS {
            self.said.clear();
        }
        self.said.insert(said, request.clone());
        Ok(request)
    }

    fn turn(&mut self, db: &Connection, id: i64) -> Result<Option<TurnId>> {
        if id == 0 {
            return Ok(None);
        }
        if let Some(turn) = self.turns.get(&id) {
            return Ok(Some(turn.clone()));
        }
        let turn = TurnId::new(texts::read(db, id)?);
        if self.turns.len() >= REMEMBERED {
            self.turns.clear();
        }
        self.turns.insert(id, turn.clone());
        Ok(Some(turn))
    }
}
