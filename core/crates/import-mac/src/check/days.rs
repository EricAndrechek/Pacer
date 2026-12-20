//! The sums of each day, model and account: added up by SQLite from the columns of the old
//! file, and as this store answers them.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::AddAssign;

use pacer_domain::{Day, Tokens, UtcMs, Zone};
use pacer_ports::{Bucket, Dim, Filter, Grain, Store, UsageQuery};
use pacer_source_claude::{mac, provider};

use crate::error::Result;
use crate::old::{OldStore, REQUESTS, filled, int, ms_of};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Requests, each kind of token, and how many of those that were written were thought.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts(pub [i64; 7]);

impl Counts {
    /// All but the thinking.
    pub fn plain(&self) -> &[i64] {
        &self.0[..6]
    }

    /// The five kinds of tokens.
    pub fn tokens(&self) -> &[i64] {
        &self.0[1..6]
    }

    pub fn written(&self) -> i64 {
        self.0[2]
    }

    pub fn thinking(&self) -> i64 {
        self.0[6]
    }

    /// Whether each number is one of these two, or between them.
    fn is_between(&self, one: &Self, other: &Self) -> bool {
        let all = std::iter::zip(&self.0, std::iter::zip(&one.0, &other.0));
        all.into_iter()
            .all(|(it, (a, b))| (a.min(b)..=a.max(b)).contains(&it))
    }
}

impl AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        for (sum, number) in self.0.iter_mut().zip(other.0) {
            *sum += number;
        }
    }
}

impl From<&Tokens> for Counts {
    fn from(tokens: &Tokens) -> Self {
        let count = |tokens: Option<u64>| tokens.unwrap_or(0) as i64; // a fact has at most 10^12
        Self([
            1,
            count(tokens.input),
            count(tokens.output),
            count(tokens.cache_read),
            count(tokens.cache_write_5m),
            count(tokens.cache_write_1h),
            count(tokens.thinking),
        ])
    }
}

/// A day, and what it is told apart by.
pub type Group<D> = (D, Vec<Option<String>>);

/// The sums of each UTC day, model and account.
#[derive(Debug, Default)]
pub struct Days(BTreeMap<Group<Day>, Counts>);

impl Days {
    pub fn add(&mut self, at: UtcMs, model: Option<&str>, account: Option<&str>, counts: Counts) {
        let day = Day(at.0.div_euclid(DAY_MS));
        let by = [model, account].map(|it| it.map(str::to_owned));
        *self.0.entry((day, by.into())).or_default() += counts;
    }

    pub fn here(store: &dyn Store) -> Result<Self> {
        let counted = counted(store, Zone::utc(), vec![Dim::Model, Dim::Account])?;
        let counted = counted.into_iter();
        Ok(Self(
            counted
                .map(|(group, (counts, ..))| (group, counts))
                .collect(),
        ))
    }

    pub fn there(old: &OldStore) -> Result<Self> {
        let mut days = Self::default();
        let sql = format!(
            "SELECT {} / {DAY_MS}, ZMODEL, {}, count(*), sum(ZINPUTTOKENS), sum(ZOUTPUTTOKENS), \
             sum(ZCACHEREADTOKENS), sum(ZCACHECREATION5MTOKENS), sum(ZCACHECREATION1HTOKENS), \
             sum({}) FROM {} WHERE ZSAMPLEDAT IS NOT NULL GROUP BY 1, 2, 3",
            ms_of("ZSAMPLEDAT"),
            old.column(&REQUESTS, "ZACCOUNTID"),
            old.column(&REQUESTS, "ZTHINKINGTOKENS"),
            REQUESTS.name
        );
        old.each(&sql, [], |row| {
            let mut counts = [0; 7];
            for (count, column) in counts.iter_mut().zip(3..) {
                *count = int(row, column)?.unwrap_or(0);
            }
            let day = Day(int(row, 0)?.unwrap_or(0));
            let account = filled(row, 2)?.and_then(|id| mac::account(&id));
            let by = vec![filled(row, 1)?, account.map(|id| id.to_string())];
            *days.0.entry((day, by)).or_default() += Counts(counts);
            Ok(true)
        })?;
        Ok(days)
    }

    /// How many groups are in neither of the two as they are in this one, nor between them.
    pub fn uneven(&self, one: &Self, other: &Self) -> u64 {
        let all = [self, one, other].map(|days| days.0.keys());
        let groups: BTreeSet<_> = all.into_iter().flatten().collect();
        let uneven = groups.into_iter().filter(|group| {
            let of = |days: &Self| days.0.get(*group).copied().unwrap_or_default();
            !of(self).is_between(&of(one), &of(other))
        });
        uneven.count() as u64
    }
}

/// What the store answers for each day, with what it cost and how many had no price.
pub fn counted(
    store: &dyn Store,
    zone: Zone,
    by: Vec<Dim>,
) -> Result<BTreeMap<Group<Day>, (Counts, f64, u64)>> {
    let query = UsageQuery {
        filter: Filter {
            providers: Some(BTreeSet::from([provider()])),
            ..Filter::default()
        },
        grain: Grain::Day,
        zone,
        by,
        ..UsageQuery::default()
    };
    let rows = store.usage(&query)?.value.into_iter().filter_map(|row| {
        let Bucket::Day(day) = row.bucket else {
            return None;
        };
        let (usage, tokens) = (&row.usage, &row.usage.tokens);
        let kinds = [
            usage.requests,
            tokens.input.sum,
            tokens.output.sum,
            tokens.cache_read.sum,
            tokens.cache_write_5m.sum,
            tokens.cache_write_1h.sum,
            tokens.thinking.sum,
        ];
        let counts = Counts(kinds.map(|sum| sum as i64));
        let cost = usage.cost.all().0 as f64 / 1e9;
        Some(((day, row.by), (counts, cost, usage.unpriced)))
    });
    Ok(rows.collect())
}
