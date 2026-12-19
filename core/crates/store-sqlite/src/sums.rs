//! The rows of `usage`: sums per quarter hour, work and account, held in memory while
//! a batch changes them and then written once.

use std::collections::{BTreeSet, HashMap};

use pacer_domain::{Cost, NanoUsd, Slot, Tally, TokenTotals, Usage, UtcMs};
use rusqlite::{Connection, Row, params, params_from_iter};

use crate::error::{Result, UNREADABLE};
use crate::number;

/// How many to hold at most.
const HELD: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub slot: i64,
    pub work: i64,
    pub account: i64,
}

#[derive(Debug, Clone)]
struct Sum {
    key: Key,
    items: i64,
    first: i64,
    last: i64,
    usage: Usage,
    /// The first or the last was taken away, and which is now has to be looked up.
    unsure: bool,
}

#[derive(Default)]
pub struct Sums {
    held: HashMap<i64, Sum>,
    ids: HashMap<Key, i64>,
    changed: BTreeSet<i64>,
    /// The highest number given to a row.
    last_id: Option<i64>,
}

impl Sums {
    /// The row with this key, made when there is none.
    pub fn row(&mut self, db: &Connection, key: Key) -> Result<i64> {
        if let Some(id) = self.ids.get(&key) {
            return Ok(*id);
        }
        let Key {
            slot,
            work,
            account,
        } = key;
        let sql = select_usage!("slot = ?1 AND work = ?2 AND account = ?3");
        let found = find(db, sql, &[slot, work, account])?;
        let (id, sum) = match found {
            Some(found) => found,
            None => {
                let last = match self.last_id {
                    Some(last) => last,
                    None => db.query_row("SELECT coalesce(max(id), 0) FROM usage", [], |row| {
                        row.get(0)
                    })?,
                };
                self.last_id = Some(last + 1);
                let new = Sum {
                    key,
                    items: 0,
                    first: 0,
                    last: 0,
                    usage: Usage::default(),
                    unsure: false,
                };
                (last + 1, new)
            }
        };
        self.hold(id, sum);
        Ok(id)
    }

    pub fn key(&mut self, db: &Connection, id: i64) -> Result<Key> {
        Ok(self.sum(db, id)?.key)
    }

    pub fn add(&mut self, db: &Connection, id: i64, at: UtcMs, usage: &Usage) -> Result<()> {
        self.changed.insert(id);
        let sum = self.sum(db, id)?;
        (sum.first, sum.last) = match sum.items {
            0 => (at.0, at.0),
            _ => (sum.first.min(at.0), sum.last.max(at.0)),
        };
        sum.items += 1;
        sum.usage.add(usage);
        Ok(())
    }

    /// Undoes [`Sums::add`] of the same.
    pub fn take(&mut self, db: &Connection, id: i64, at: UtcMs, usage: &Usage) -> Result<()> {
        self.changed.insert(id);
        let sum = self.sum(db, id)?;
        sum.unsure |= at.0 == sum.first || at.0 == sum.last;
        sum.items -= 1;
        sum.usage.take_away(usage);
        Ok(())
    }

    fn sum(&mut self, db: &Connection, id: i64) -> Result<&mut Sum> {
        if !self.held.contains_key(&id) {
            let (_, sum) = find(db, select_usage!("id = ?1"), &[id])?.ok_or(UNREADABLE)?;
            self.hold(id, sum);
        }
        self.held.get_mut(&id).ok_or(UNREADABLE)
    }

    fn hold(&mut self, id: i64, sum: Sum) {
        self.ids.insert(sum.key, id);
        self.held.insert(id, sum);
    }

    pub fn is_full(&self) -> bool {
        self.held.len() >= HELD
    }

    /// Writes what changed. The requests that are counted must be stored by now.
    pub fn write(&mut self, db: &Connection) -> Result<()> {
        for id in std::mem::take(&mut self.changed) {
            let sum = self.held.get_mut(&id).ok_or(UNREADABLE)?;
            // New costs that are being worked out for it are no longer its own.
            db.prepare_cached("DELETE FROM reprice WHERE used = ?1")?
                .execute([id])?;
            if sum.items == 0 {
                db.prepare_cached("DELETE FROM usage WHERE id = ?1")?
                    .execute([id])?;
                self.ids.remove(&sum.key);
                self.held.remove(&id);
                continue;
            }
            if std::mem::take(&mut sum.unsure) {
                (sum.first, sum.last) = bounds(db, id)?;
            }
            write(db, id, sum)?;
        }
        if self.is_full() {
            self.held.clear();
            self.ids.clear();
        }
        Ok(())
    }
}

fn bounds(db: &Connection, id: i64) -> Result<(i64, i64)> {
    let sql = "SELECT min(at), max(at) FROM ( \
                 SELECT coalesce(settled, at) AS at FROM request WHERE used = ?1 \
                 UNION ALL SELECT at FROM standing WHERE used = ?1)";
    let mut select = db.prepare_cached(sql)?;
    Ok(select.query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

/// The columns [`usage`] reads, in its order.
macro_rules! usage_columns {
    () => {
        "requests, unpriced, tokens, costs"
    };
}
macro_rules! select_usage {
    ($which:literal) => {
        concat!(
            "SELECT id, slot, work, account, items, first, last, ",
            crate::sums::usage_columns!(),
            " FROM usage WHERE ",
            $which
        )
    };
}
pub(crate) use {select_usage, usage_columns};

/// The sums in the columns from `from` on.
pub fn usage(row: &Row, from: usize) -> Result<Usage> {
    let mut packed = blob(row, from + 2)?;
    let mut tally = || -> Result<Tally> {
        Ok(Tally {
            sum: number::pull(&mut packed)?,
            reported: number::pull(&mut packed)?,
        })
    };
    Ok(Usage {
        tokens: TokenTotals {
            input: tally()?,
            output: tally()?,
            cache_read: tally()?,
            cache_write_5m: tally()?,
            cache_write_1h: tally()?,
            input_mixed: tally()?,
            thinking: tally()?,
        },
        requests: row.get::<_, i64>(from)?.cast_unsigned(),
        unpriced: row.get::<_, i64>(from + 1)?.cast_unsigned(),
        cost: costs(row, from + 3)?,
    })
}

fn blob<'r>(row: &'r Row, column: usize) -> Result<&'r [u8]> {
    let blob = row.get_ref(column)?.as_blob();
    Ok(blob.map_err(rusqlite::Error::from)?)
}

/// What [`pack_costs`] made, in the column `column`.
pub fn costs(row: &Row, column: usize) -> Result<Cost> {
    let mut packed = blob(row, column)?;
    let mut parts = [NanoUsd(0); 5];
    for part in &mut parts {
        *part = NanoUsd(number::pull(&mut packed)?.cast_signed());
    }
    Ok(parts.into())
}

pub fn pack_costs(cost: &Cost) -> Vec<u8> {
    let mut packed = Vec::with_capacity(24);
    for NanoUsd(part) in cost.parts() {
        number::push(&mut packed, part.cast_unsigned());
    }
    packed
}

/// One value and not a column for each number: a month's answer reads 20,000 of them.
fn pack(tokens: &TokenTotals) -> Vec<u8> {
    let TokenTotals {
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        input_mixed,
        thinking,
    } = tokens;
    let mut packed = Vec::with_capacity(48);
    for tally in [
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        input_mixed,
        thinking,
    ] {
        number::push(&mut packed, tally.sum);
        number::push(&mut packed, tally.reported);
    }
    packed
}

fn find(db: &Connection, sql: &str, values: &[i64]) -> Result<Option<(i64, Sum)>> {
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query(params_from_iter(values))?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let sum = Sum {
        key: Key {
            slot: row.get(1)?,
            work: row.get(2)?,
            account: row.get(3)?,
        },
        items: row.get(4)?,
        first: row.get(5)?,
        last: row.get(6)?,
        usage: usage(row, 7)?,
        unsure: false,
    };
    Ok(Some((row.get(0)?, sum)))
}

fn write(db: &Connection, id: i64, sum: &Sum) -> Result<()> {
    let Sum {
        key: Key {
            slot,
            work,
            account,
        },
        items,
        first,
        last,
        usage,
        unsure: _,
    } = sum;
    let Usage {
        requests,
        tokens,
        cost,
        unpriced,
    } = usage;
    let mut write = db.prepare_cached(
        "INSERT OR REPLACE INTO usage (slot, work, account, id, items, first, last, \
         requests, unpriced, tokens, costs) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    write.execute(params![
        slot,
        work,
        account,
        id,
        items,
        first,
        last,
        requests.cast_signed(),
        unpriced.cast_signed(),
        pack(tokens),
        pack_costs(cost),
    ])?;
    Ok(())
}

/// The quarter hour something at `at` is counted in.
pub fn slot_of(at: UtcMs) -> i64 {
    let Slot(slot) = at.slot();
    slot
}
