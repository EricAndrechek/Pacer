//! The requests that are counted, by when they were made: what a live estimate adds up.

use std::collections::HashMap;
use std::ops::Range;

use pacer_domain::{AccountId, SLOT_MS, UtcMs};
use pacer_ports::{CountedPage, CountedRequest};
use rusqlite::Connection;

use crate::error::Result;
use crate::requests::Reader;
use crate::texts;

/// So many requests at the most have room in a page before any is read: whoever asks for all
/// there are at once gets a page that grows.
const ROOM: usize = 16_384;

/// See [`pacer_ports::Views::counted`]. The rows of `usage` are found by their quarter hours,
/// and each request in them as it is counted: a request is in the quarter hour of its time.
/// Of those, only the requests of `time` are read: a live estimate asks for the last minutes
/// with every change of the store, and read whole, the quarter hours they are in were up to
/// four times as much.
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
    // Room for a page from the start. Grown as it filled, a page of 5,000 was allocated a
    // dozen times over, each time twice as large, and a Mac's allocator keeps megabytes that
    // were freed for seconds: read one after the other, the pages of a history were most of
    // what the daemon held at its fullest. Room that is not written to is held by nobody.
    let room = most.min(ROOM);
    page.requests.reserve(room + room / 4);
    let mut reader = Reader::default();
    let mut counted = Reader::counted_between_in(db)?;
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
        for stored in reader.counted_between(db, &mut counted, used, time)? {
            if time.contains(&stored.request.at) {
                page.requests.push(CountedRequest {
                    account: account.clone(),
                    request: stored.request,
                });
            }
        }
    }
    // As the memory store has them: by time, then by what each is. Few are of one moment, and
    // only of those is a key made: made of every one, the keys were a tenth of what a page
    // allocated, and a copy of each request to make them of was half of the rest. Sorted in
    // place, with no second list of half the page: no two have one key, so none can change
    // places with its like.
    page.requests.sort_unstable_by(|a, b| {
        let (a, b) = (&a.request, &b.request);
        a.at.cmp(&b.at).then_with(|| a.key().cmp(&b.key()))
    });
    Ok(page)
}
