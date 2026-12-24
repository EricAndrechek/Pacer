//! The requests that are counted, by when they were made: what a live estimate adds up.

use std::collections::HashMap;
use std::ops::Range;

use pacer_domain::{AccountId, Fact, SLOT_MS, UtcMs};
use pacer_ports::{CountedPage, CountedRequest};
use rusqlite::Connection;

use crate::error::Result;
use crate::requests::Reader;
use crate::texts;

/// See [`pacer_ports::Views::counted`]. The rows of `usage` are found by their quarter hours,
/// and each request in them as it is counted: a request is in the quarter hour of its time.
pub fn counted(db: &Connection, time: &Range<UtcMs>, most: usize) -> Result<CountedPage> {
    crate::answers::are_counted(db)?;
    let mut page = CountedPage::default();
    if time.start >= time.end {
        return Ok(page);
    }
    let from = time.start.0.div_euclid(SLOT_MS);
    // The quarter hour that `end` is in, unless it begins it.
    let to = time.end.0.saturating_add(SLOT_MS - 1).div_euclid(SLOT_MS);
    let mut select = db.prepare_cached(
        "SELECT id, slot, account FROM usage WHERE slot >= ?1 AND slot < ?2 ORDER BY slot",
    )?;
    let rows = select.query_map([from, to], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut reader = Reader::default();
    let mut accounts: HashMap<i64, Option<AccountId>> = HashMap::new();
    let mut last_slot = None;
    for row in rows {
        let (used, slot, account) = row?;
        if page.requests.len() >= most.max(1) && last_slot.is_some_and(|last| last < slot) {
            page.more_from = Some(UtcMs(slot.saturating_mul(SLOT_MS)));
            break;
        }
        last_slot = Some(slot);
        let account = match accounts.get(&account) {
            Some(known) => known.clone(),
            None => {
                let known = match account {
                    0 => None,
                    id => Some(AccountId::new(texts::read(db, id)?)),
                };
                accounts.insert(account, known.clone());
                known
            }
        };
        for stored in reader.counted_in(db, used, 0, i64::MAX)? {
            if time.contains(&stored.request.at) {
                page.requests.push(CountedRequest {
                    account: account.clone(),
                    request: stored.request,
                });
            }
        }
    }
    // As the memory store has them: by time, then by what each is. What each is, is only
    // worked out of two of one moment: it takes a copy of the request, and that for each of
    // them was a sixth of the time it took to read all of them.
    let key = |one: &CountedRequest| Fact::Request(one.request.clone()).key();
    page.requests.sort_by(|a, b| {
        let by_time = a.request.at.cmp(&b.request.at);
        by_time.then_with(|| key(a).cmp(&key(b)))
    });
    Ok(page)
}
