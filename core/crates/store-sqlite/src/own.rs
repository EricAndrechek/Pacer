//! What the own thread of a session asked last, and not its helpers.

use std::collections::HashMap;

use pacer_domain::{ModelId, ProviderId, SessionId, TRANSCRIPT, UtcMs};
use pacer_ports::{MOST_OF_HELPERS, Mark, OwnRequest};
use rusqlite::Connection;

use crate::answers::are_counted;
use crate::error::Result;
use crate::{said, texts};

/// Quarter hours in a day.
const DAY: i64 = 96;

/// The rows of `work` whose model and place are known.
const WORKS: &str = "work JOIN place ON place.id = work.place JOIN model ON model.id = work.model";
const IS_ITS: &str = "work.session = ?1 AND work.provider = ?2";

/// A row of `usage`.
struct Sum {
    slot: i64,
    last: i64,
    id: i64,
    requests: i64,
    model: i64,
}

/// See [`pacer_ports::Views::last_own_request`].
pub fn last(
    db: &Connection,
    agent: &ProviderId,
    session: &SessionId,
    until: UtcMs,
    marks: &[Mark],
) -> Result<OwnRequest> {
    are_counted(db)?;
    let of = (
        texts::find(db, session.as_str())?,
        texts::find(db, agent.as_str())?,
    );
    let (Some(session), Some(provider)) = of else {
        return Ok(OwnRequest::Unknown);
    };
    let mut whose = Whose::new(db, agent, marks)?;
    // Both go from what the session did to when, by an index: a long one has thousands of sums.
    let newest = format!(
        "SELECT max((SELECT max(slot) FROM usage WHERE usage.work = work.id AND slot < ?3)) \
         FROM {WORKS} WHERE {IS_ITS}"
    );
    let sums = format!(
        "SELECT slot, last, usage.id, usage.requests, model.name \
         FROM {WORKS} CROSS JOIN usage ON usage.work = work.id \
         WHERE {IS_ITS} AND slot >= ?3 AND slot < ?4 ORDER BY slot DESC, last DESC"
    );
    let (mut newest, mut sums) = (db.prepare_cached(&newest)?, db.prepare_cached(&sums)?);
    let mut left = MOST_OF_HELPERS as i64;
    // Nearly always the last quarter hour tells. Where it does not, a day is read in one go.
    let (mut to, mut before) = (until.slot().0 + 1, 0);
    while let Some(slot) =
        newest.query_row([session, provider, to], |row| row.get::<_, Option<i64>>(0))?
    {
        let from = slot - before;
        let rows = sums.query_map([session, provider, from, to], |row| {
            Ok(Sum {
                slot: row.get(0)?,
                last: row.get(1)?,
                id: row.get(2)?,
                requests: row.get(3)?,
                model: row.get(4)?,
            })
        })?;
        let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for sums in rows.chunk_by(|one, other| one.slot == other.slot) {
            left -= sums.iter().map(|sum| sum.requests).sum::<i64>();
            if left < 0 {
                return Ok(OwnRequest::Further);
            }
            let mut found: Option<(i64, Option<String>)> = None;
            for sum in sums {
                if found.as_ref().is_some_and(|(at, _)| *at > sum.last) {
                    break;
                }
                if let Some((at, is_sure)) = whose.last_in(db, sum.id)? {
                    let model = is_sure.then(|| texts::read(db, sum.model)).transpose()?;
                    found = found.max(Some((at, model)));
                }
            }
            if let Some((at, model)) = found {
                return Ok(model.map_or(OwnRequest::Unknown, |model| OwnRequest::Last {
                    model: ModelId::new(model),
                    at: UtcMs(at),
                }));
            }
        }
        (to, before) = (from, DAY - 1);
    }
    Ok(OwnRequest::Unknown)
}

/// Tells a session's own requests by what they say: a few hundred lists for thousands of them.
struct Whose {
    transcript: Option<i64>,
    marks: Vec<i64>,
    /// `None` is a helper's. The others are sure to be none, or not.
    known: HashMap<i64, Option<bool>>,
}

impl Whose {
    fn new(db: &Connection, agent: &ProviderId, marks: &[Mark]) -> Result<Self> {
        let find = |name: &str, value| texts::find(db, &said::field(name, value));
        let marks = marks
            .iter()
            .filter_map(|(name, value)| find(&format!("{agent}.{name}"), value).transpose());
        Ok(Self {
            marks: marks.collect::<Result<_>>()?,
            transcript: find("source", &TRANSCRIPT.into())?,
            known: HashMap::new(),
        })
    }

    fn of(&mut self, db: &Connection, said: i64) -> Result<Option<bool>> {
        if let Some(whose) = self.known.get(&said) {
            return Ok(*whose);
        }
        let parts = said::parts(db, said)?;
        let is_helpers = parts.iter().any(|part| self.marks.contains(part));
        let is_sure = self.transcript.is_some_and(|it| parts.contains(&it));
        let whose = (!is_helpers).then_some(is_sure);
        self.known.insert(said, whose);
        Ok(whose)
    }

    /// When the last request in a row of `usage` was that is no helper's, and whether that is
    /// sure. By the time it was made, which is the one it is counted at
    /// ([`crate::requests::Reader::counted_between_in`]).
    fn last_in(&mut self, db: &Connection, used: i64) -> Result<Option<(i64, bool)>> {
        let mut select = db.prepare_cached(
            "SELECT said, max(at) FROM request \
             WHERE used = ?1 AND (rest IS NULL OR json_extract(rest, '$.part') IS NULL) \
             GROUP BY said ORDER BY 2 DESC",
        )?;
        let mut rows = select.query([used])?;
        let mut found: Option<(i64, bool)> = None;
        while let Some(row) = rows.next()? {
            let at = row.get(1)?;
            if found.is_some_and(|(last, _)| last > at) {
                break;
            }
            found = found.max(self.of(db, row.get(0)?)?.map(|is_sure| (at, is_sure)));
        }
        Ok(found)
    }
}
