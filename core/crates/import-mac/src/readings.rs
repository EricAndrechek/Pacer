//! Rows of limits as readings. One answer of the server is in up to three tables, a row for
//! each limit, and the same once more in the archive when the app had moved it there.

use std::collections::BTreeMap;

use pacer_domain::{LimitId, LimitReading, SourceId, UtcMs, WriterId};
use pacer_source_claude::mac::{Limit, Poll, account};
use rusqlite::Row;

use crate::error::Result;
use crate::old::{
    ARCHIVE, EXTRA_USAGE, LIMITS, OldStore, Table, WINDOWS, filled, int, ms_of, real, seconds, time,
};
use crate::{mark, say};

/// What of each table goes into which of the columns read below.
const FROM: [(&Table, &str, [&str; 13]); 6] = [
    (
        &WINDOWS,
        "",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "ZWINDOW",
            "",
            "ZUSEDPERCENTAGE",
            "ZRESETSAT",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        &LIMITS,
        "",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "",
            "ZKIND",
            "ZPERCENT",
            "ZRESETSAT",
            "ZMODELID",
            "ZMODELDISPLAYNAME",
            "ZSURFACE",
            "ZSEVERITY",
            "ZISACTIVE",
            "",
        ],
    ),
    (
        &EXTRA_USAGE,
        "",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "ZAMOUNTCENTS",
        ],
    ),
    (
        &ARCHIVE,
        "rate_limit",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "ZWINDOW",
            "",
            "ZUSEDPERCENTAGE",
            "ZRESETSAT",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
    ),
    (
        &ARCHIVE,
        "usage_limit",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "",
            "ZLIMITKIND",
            "ZUSEDPERCENTAGE",
            "ZRESETSAT",
            "ZMODELID",
            "ZMODELDISPLAYNAME",
            "ZSURFACE",
            "ZSEVERITY",
            "ZISACTIVE",
            "",
        ],
    ),
    (
        &ARCHIVE,
        "extra_usage",
        [
            "ZSAMPLEDAT",
            "ZACCOUNTID",
            "ZSOURCE",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "ZAMOUNTCENTS",
        ],
    ),
];

const NAMES: [&str; 13] = [
    "at",
    "account",
    "source",
    "window",
    "kind",
    "percent",
    "resets",
    "model_id",
    "model_name",
    "surface",
    "severity",
    "is_active",
    "cents",
];

/// All tables as one, of which the archive says in a column what a row is.
fn all(old: &OldStore) -> Option<String> {
    let parts = FROM.iter().filter(|(table, ..)| old.has(table));
    let parts = parts.map(|(table, kind, columns)| {
        let columns = std::iter::zip(columns, NAMES).map(|(column, name)| match *column {
            "" => format!("NULL AS {name}"),
            column => format!("{} AS {name}", old.column(table, column)),
        });
        let columns = columns.collect::<Vec<_>>().join(", ");
        let only = match *kind {
            "" => String::new(),
            kind => format!(" WHERE ZKIND = '{kind}'"),
        };
        format!("SELECT {columns} FROM {}{only}", table.name)
    });
    let parts: Vec<_> = parts.collect();
    (!parts.is_empty()).then(|| parts.join(" UNION ALL "))
}

/// How many rows there are for [`answers`] to read, or a few more.
pub fn count(old: &OldStore) -> Result<u64> {
    let mut count = 0;
    for (table, kind, _) in &FROM {
        let holds = match *kind {
            "" => "1".to_owned(),
            kind => format!("ZKIND = '{kind}'"),
        };
        count += old.count(table, &holds, [])?;
    }
    Ok(count)
}

/// The rows of one answer.
#[derive(Default)]
struct Rows {
    at: Option<UtcMs>,
    account: Option<String>,
    source: String,
    limits: Vec<Limit>,
    cents: Option<i64>,
    /// How many rows of the file these are.
    count: u64,
}

pub struct Answered {
    pub at: UtcMs,
    pub readings: Vec<LimitReading>,
    pub rows: u64,
}

/// What the server answered each time, the oldest first, from `since` on.
pub fn answers(
    old: &OldStore,
    since: UtcMs,
    writer: &WriterId,
    mut each: impl FnMut(Answered) -> Result<bool>,
) -> Result<()> {
    let Some(all) = all(old) else { return Ok(()) };
    let sql = format!(
        "SELECT * FROM ({all}) WHERE at >= ?1 AND source IS NOT NULL ORDER BY at, source, account"
    );
    let mut rows = Rows::default();
    let mut goes_on = true;
    // Times can be finer than a millisecond in the file, and `since` was rounded, maybe up. What
    // is read once more by this is the same reading again.
    let since = UtcMs(since.0.saturating_sub(1));
    old.each(&sql, [seconds(since)], |row| {
        let Some(at) = time(row, 0)? else {
            return Ok(true);
        };
        let (account, source) = (filled(row, 1)?, filled(row, 2)?.unwrap_or_default());
        let is_same = rows.at == Some(at) && rows.account == account && rows.source == source;
        if !is_same {
            let before = std::mem::replace(
                &mut rows,
                Rows {
                    at: Some(at),
                    account,
                    source,
                    ..Rows::default()
                },
            );
            goes_on = before.read(writer).map_or(Ok(true), &mut each)?;
        }
        rows.count += 1;
        match int(row, 12)? {
            Some(cents) => rows.cents = Some(cents),
            None => rows.limits.extend(limit(row)?),
        }
        Ok(goes_on)
    })?;
    if goes_on && let Some(last) = rows.read(writer) {
        each(last)?;
    }
    Ok(())
}

fn limit(row: &Row) -> Result<Option<Limit>> {
    let Some(percent) = real(row, 5)? else {
        return Ok(None);
    };
    Ok(Some(Limit {
        window: filled(row, 3)?,
        kind: filled(row, 4)?,
        percent,
        resets: time(row, 6)?,
        model_id: filled(row, 7)?,
        model_name: filled(row, 8)?,
        surface: filled(row, 9)?,
        severity: filled(row, 10)?,
        is_active: int(row, 11)? == Some(1),
    }))
}

impl Rows {
    fn read(self, writer: &WriterId) -> Option<Answered> {
        let at = self.at?;
        let poll = Poll {
            writer,
            account: self.account.as_deref(),
            at,
            source: &self.source,
            limits: &self.limits,
        };
        let mut readings = poll.readings();
        if let (Some(first), Some(cents)) = (readings.first_mut(), self.cents) {
            say(&mut first.extras, "extra_usage_cents", cents.into());
        }
        for reading in &mut readings {
            mark(&mut reading.extras);
        }
        readings.retain(|reading| pacer_domain::Fact::from(reading.clone()).check().is_ok());
        Some(Answered {
            at,
            readings,
            rows: self.count,
        })
    }
}

/// How often the app wrote down what was paid beyond the plan with no limit of the same moment.
/// It is kept with a reading, so there is none to keep it with.
pub fn paid_alone(old: &OldStore) -> Result<u64> {
    let Some(all) = all(old) else { return Ok(0) };
    let ms = ms_of("at");
    let sql = format!(
        "SELECT count(*) FROM (SELECT 1 FROM ({all}) GROUP BY {ms}, source, nullif(account, '') \
         HAVING count(cents) > 0 AND (at IS NULL OR source IS NULL OR count(CASE WHEN \
         cents IS NULL AND percent BETWEEN 0 AND 1e6 AND coalesce(nullif(window, ''), \
         nullif(kind, ''), nullif(model_id, ''), nullif(model_name, '')) IS NOT NULL \
         THEN 1 END) = 0))"
    );
    let mut alone = 0;
    old.each(&sql, [], |row| {
        alone = int(row, 0)?.unwrap_or(0).unsigned_abs();
        Ok(false)
    })?;
    Ok(alone)
}

/// One limit of one account from one source, as the old file tells them apart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Series {
    pub limit: LimitId,
    pub source: SourceId,
}

/// The last moment of a minute that the old file has a row of, and the percentage then. Two
/// tables could say it a little differently, so it is the lowest and the highest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Last {
    pub at: UtcMs,
    pub percent: (f64, f64),
    /// When this store has the minute from, and the share then, once that was looked up.
    pub here: Option<(UtcMs, f64)>,
}

/// By the number of the minute.
pub type Minutes = BTreeMap<i64, Last>;

/// What the old file says of every minute of each limit. Added up by SQLite, with nothing
/// from the way readings are made but the names of the limits. The rows whose limit has no
/// name here are counted.
pub fn minutes(
    old: &OldStore,
    mut owner: impl FnMut(&LimitReading) -> Option<pacer_domain::AccountId>,
    writer: &WriterId,
) -> Result<(BTreeMap<Series, Minutes>, u64)> {
    let (mut series, mut unnamed) = (BTreeMap::new(), 0);
    let Some(all) = all(old) else {
        return Ok((series, unnamed));
    };
    let ms = ms_of("at");
    // With a single `max`, SQLite takes the other columns from the row that has it.
    let sql = format!(
        "SELECT max({ms}), account, source, window, kind, percent, NULL, model_id, model_name, \
         surface, NULL, NULL, count(*) FROM ({all}) WHERE at IS NOT NULL AND cents IS NULL \
         GROUP BY account, source, window, kind, model_id, model_name, surface, {ms} / 60000"
    );
    // Names are few and the same for every minute.
    let mut named: BTreeMap<_, Option<LimitReading>> = BTreeMap::new();
    old.each(&sql, [], |row| {
        let at = UtcMs(int(row, 0)?.unwrap_or(0));
        let (whose, source) = (filled(row, 1)?, filled(row, 2)?.unwrap_or_default());
        let count = int(row, 12)?.unwrap_or(0).unsigned_abs();
        let limit =
            limit(row)?.filter(|limit| (0.0..=1e6).contains(&limit.percent) && !source.is_empty());
        let Some(limit) = limit else {
            unnamed += count;
            return Ok(true);
        };
        let percent = limit.percent;
        let name = (
            whose.clone(),
            source.clone(),
            limit.window.clone(),
            limit.kind.clone(),
            (
                limit.model_id.clone(),
                limit.model_name.clone(),
                limit.surface.clone(),
            ),
        );
        let reading = named.entry(name).or_insert_with(|| {
            let poll = Poll {
                writer,
                account: whose.as_deref(),
                at,
                source: &source,
                limits: std::slice::from_ref(&limit),
            };
            poll.readings().pop()
        });
        let Some(reading) = reading else {
            unnamed += count;
            return Ok(true);
        };
        let mut limit = reading.limit();
        if whose.as_deref().and_then(account).is_none() {
            let mut reading = reading.clone();
            reading.at = at;
            limit.account = owner(&reading);
        }
        let source = reading.source.clone();
        let minutes: &mut BTreeMap<_, _> = series.entry(Series { limit, source }).or_default();
        // The same limit is in two tables under two names.
        let here = Last {
            at,
            percent: (percent, percent),
            here: None,
        };
        let last = minutes.entry(at.0.div_euclid(60_000)).or_insert(here);
        if at > last.at {
            *last = here;
        } else if at == last.at {
            last.percent = (last.percent.0.min(percent), last.percent.1.max(percent));
        }
        Ok(true)
    })?;
    Ok((series, unnamed))
}
