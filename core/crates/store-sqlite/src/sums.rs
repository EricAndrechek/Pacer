//! The rows of `usage`: sums per quarter hour, work and account, held in memory while
//! a batch changes them and then written once.

use std::collections::{BTreeSet, HashMap};

use pacer_domain::{NanoUsd, Slot, Tally, TokenTotals, Usage, UtcMs};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};

use crate::error::{Result, UNREADABLE};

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
        "requests, cost, unpriced, input, output, cache_read, cache_5m, cache_1h, mixed, thinking, \
         input_of, output_of, cache_read_of, cache_5m_of, cache_1h_of, mixed_of, thinking_of"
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
pub fn usage(row: &Row, from: usize) -> rusqlite::Result<Usage> {
    let number = |column: usize| row.get::<_, i64>(from + column);
    let tally = |kind: usize| -> rusqlite::Result<Tally> {
        Ok(Tally {
            sum: number(3 + kind)?.cast_unsigned(),
            reported: number(10 + kind)?.cast_unsigned(),
        })
    };
    Ok(Usage {
        requests: number(0)?.cast_unsigned(),
        cost: NanoUsd(number(1)?),
        unpriced: number(2)?.cast_unsigned(),
        tokens: TokenTotals {
            input: tally(0)?,
            output: tally(1)?,
            cache_read: tally(2)?,
            cache_write_5m: tally(3)?,
            cache_write_1h: tally(4)?,
            input_mixed: tally(5)?,
            thinking: tally(6)?,
        },
    })
}

fn find(db: &Connection, sql: &str, values: &[i64]) -> Result<Option<(i64, Sum)>> {
    let read = |row: &Row| {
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
        Ok((row.get(0)?, sum))
    };
    let mut select = db.prepare_cached(sql)?;
    Ok(select
        .query_row(params_from_iter(values), read)
        .optional()?)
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
    let TokenTotals {
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        input_mixed,
        thinking,
    } = tokens;
    let kinds = [
        input,
        output,
        cache_read,
        cache_write_5m,
        cache_write_1h,
        input_mixed,
        thinking,
    ];
    let [sums, reported] = [
        kinds.map(|tally| tally.sum.cast_signed()),
        kinds.map(|tally| tally.reported.cast_signed()),
    ];
    let mut write = db.prepare_cached(
        "INSERT OR REPLACE INTO usage (slot, work, account, id, items, first, last, requests, cost, \
         unpriced, input, output, cache_read, cache_5m, cache_1h, mixed, thinking, input_of, output_of, \
         cache_read_of, cache_5m_of, cache_1h_of, mixed_of, thinking_of) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, \
         ?19, ?20, ?21, ?22, ?23, ?24)",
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
        cost.0,
        unpriced.cast_signed(),
        sums[0],
        sums[1],
        sums[2],
        sums[3],
        sums[4],
        sums[5],
        sums[6],
        reported[0],
        reported[1],
        reported[2],
        reported[3],
        reported[4],
        reported[5],
        reported[6],
    ])?;
    Ok(())
}

/// The quarter hour something at `at` is counted in.
pub fn slot_of(at: UtcMs) -> i64 {
    let Slot(slot) = at.slot();
    slot
}
