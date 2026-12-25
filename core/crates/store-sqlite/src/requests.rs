//! Requests as rows, and rows as the requests they were.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use pacer_domain::{Extras, ProviderId, Request, RequestId, Tokens, TurnId, UtcMs, settle};
use rusqlite::types::ValueRef;
use rusqlite::{CachedStatement, Connection, Row, Statement, params, params_from_iter};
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
    "known_as",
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

/// The same for all that [`settle`] must see together ([`Request::group`]).
fn group_of(request: &Request) -> (&ProviderId, Option<&str>, Option<&str>) {
    let id = &request.id;
    (&request.provider, id.request(), id.stand_in())
}

/// Where the index keeps every copy of `request`.
pub fn group(request: &Request) -> i64 {
    let id = request.id.request().or(request.id.stand_in());
    Packed::new(id.unwrap_or_default()).place()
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
        let id = request.id.request();
        let message = request.id.message().or(request.id.stand_in());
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
        source,
        reader,
        at: _,
        id,
        session,
        other_sessions,
        turn: _,
        model,
        folder,
        other_folders,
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
    let sessions = other_sessions.iter().map(|id| id.as_str());
    sessions.for_each(|session| add(Some(session)));
    add(None);
    other_folders.iter().for_each(|folder| add(Some(folder)));
    add(None);
    add(Some(source.as_str()));
    add(session.as_ref().map(|id| id.as_str()));
    add(model.as_ref().map(|id| id.as_str()));
    add(folder.as_deref());
    add(login.as_ref().map(|id| id.as_str()));
    add(client.as_deref());
    add(speed.as_deref());
    add(region.as_deref());
    key.push(u8::from(*finished));
    key.extend(reader.to_le_bytes());
    serde_json::to_writer(&mut *key, extras)?;
    // Only a request of several parts is another than its ids alone make.
    Ok(*id == id_of(id.request(), id.message().or(id.stand_in())) && cost.is_none())
}

/// The id that the two columns make.
fn id_of(request: Option<&str>, message: Option<&str>) -> RequestId {
    id_from(request.map(str::to_owned), message.map(str::to_owned))
}

/// The same, of texts that become the id's own: a row is read into them, and no second copy
/// is made of either.
fn id_from(request: Option<String>, message: Option<String>) -> RequestId {
    match request {
        Some(request) => RequestId::new(request, message),
        None => RequestId::known_as(message.unwrap_or_default()),
    }
}

/// What `rest` holds, if all of it is numbers that a provider added: [`Lists::say`] puts those
/// there, and the fields of [`VARIES`], which have no dot in their names.
fn added(rest: &str) -> Option<Extras> {
    let fields: BTreeMap<String, Value> = serde_json::from_str(rest).ok()?;
    let only = fields
        .iter()
        .all(|(name, value)| name.contains('.') && value.is_number());
    only.then(|| fields.into_iter().collect())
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
        copies.retain(|stored| group_of(&stored.request) == group_of(request));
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
        let counted = self.all(db, sql, &[used, n, limit])?;
        self.settled(db, counted)
    }

    /// The statement of [`Self::counted_between`], for whoever asks it of many rows of
    /// `usage` in a row: found once, and not for each of them. `BETWEEN` works the time of a
    /// request out once, where two comparisons did twice, for each request of 70 days when
    /// the live estimates start.
    ///
    /// By `at` alone, which is the time it is counted at: where a counted copy has `settled`,
    /// that is its own time too (`counting.rs`: [`settle`] keeps the time of the copy that it
    /// makes the request of, and only that copy is counted), so `coalesce(settled, at)`, as
    /// `sums.rs` and [`Self::last_in`] have it, is the same here.
    pub fn counted_between_in(db: &Connection) -> Result<CachedStatement<'_>> {
        Ok(db.prepare_cached(select!("used = ?1 AND at BETWEEN ?2 AND ?3 ORDER BY n"))?)
    }

    /// What is counted in a row of `usage` and was made in `time`, in the order it was stored
    /// in: each request as [`settle`] makes it. Only those are read.
    pub fn counted_between(
        &mut self,
        db: &Connection,
        select: &mut Statement<'_>,
        used: i64,
        time: &Range<UtcMs>,
    ) -> Result<Vec<Stored>> {
        // Up to its end and not at it, in whole milliseconds.
        let last = time.end.0.saturating_sub(1);
        let counted = self.rows(db, select, &[used, time.start.0, last])?;
        self.settled(db, counted)
    }

    /// The last request that is counted in a row of `usage`: several, when they were made at
    /// one moment, and none where there are only totals.
    pub fn last_in(&mut self, db: &Connection, used: i64) -> Result<Vec<Request>> {
        let sql = select!(
            "used = ?1 AND coalesce(settled, at) = \
             (SELECT max(coalesce(settled, at)) FROM request WHERE used = ?1)"
        );
        let last = self.all(db, sql, &[used])?;
        let last = self.settled(db, last)?.into_iter();
        Ok(last.map(|stored| stored.request).collect())
    }

    /// Each as [`settle`] makes it of all its copies.
    fn settled(&mut self, db: &Connection, mut counted: Vec<Stored>) -> Result<Vec<Stored>> {
        for stored in &mut counted {
            if stored.settled.is_some() {
                let copies = self.copies(db, &stored.request)?;
                let settled = settle(copies.into_iter().map(|copy| copy.request).collect());
                let mut settled = settled.into_iter();
                let same = settled.find(|one| one.is_same_fact(&stored.request));
                stored.request = same.ok_or(UNREADABLE)?;
            }
        }
        Ok(counted)
    }

    fn all(&mut self, db: &Connection, sql: &str, values: &[i64]) -> Result<Vec<Stored>> {
        let mut select = db.prepare_cached(sql)?;
        self.rows(db, &mut select, values)
    }

    fn rows(
        &mut self,
        db: &Connection,
        select: &mut Statement<'_>,
        values: &[i64],
    ) -> Result<Vec<Stored>> {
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
        let id = id_from(text(5)?, text(6)?);
        let rest = match row.get_ref(15)? {
            ValueRef::Null => None,
            text => Some(text.as_str().map_err(|_| UNREADABLE)?),
        };
        let mut request = match (rest, rest.and_then(added)) {
            (None, _) => {
                let mut request = self.said(db, said)?;
                request.id = id;
                request
            }
            // Nothing but numbers that a provider added, as most are that have any: they go
            // beside what the request says besides, which is remembered. Read as JSON with
            // all of that, each took fifty allocations and a look in the store for each
            // field, and a seventh of a real history are such.
            (Some(_), Some(mut added)) => {
                let mut request = self.said(db, said)?;
                request.id = id;
                request.extras.append(&mut added);
                request
            }
            (Some(rest), None) => {
                // Its id may have a part, which only the JSON can give it.
                let id = serde_json::to_string(&id)?;
                let id = id.trim_start_matches('{').trim_end_matches('}');
                said::read(db, said, Some(rest), &format!(",\"at\":0,{id}"))?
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
        let mut request: Request = said::read(db, said, None, ",\"at\":0,\"known_as\":\"-\"")?;
        // Whoever takes a copy gives it its own id: one of no text is copied without asking
        // for memory.
        request.id = id_from(None, None);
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
