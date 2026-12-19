//! Every request: by day and model, and one by one where the two do not say the same.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::AddAssign;

use pacer_domain::{Day, Request, TRANSCRIPT, Tokens, UtcMs, Zone, settle};
use pacer_ports::{Bucket, Dim, Filter, Grain, Store, UsageQuery};
use pacer_source_claude::provider;

use crate::SOURCE;
use crate::error::Result;
use crate::known::{Known, every_request, number};
use crate::old::{OldStore, REQUESTS, filled, int, ms_of};
use crate::requests::{Taken, Why, samples};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Requests looked at one by one at a time, so that a store where every day differs needs
/// no more memory than one where none does. Only more time.
const AT_ONCE: i64 = 200_000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requests {
    /// Rows of the old file.
    pub there: u64,
    /// Of those, the ones that a transcript or telemetry tells otherwise. Their word counts.
    pub otherwise: u64,
    pub left: BTreeMap<Why, u64>,
    /// Neither here nor left out by a rule.
    pub missing: u64,
    /// Here from the old file, and not as it is there.
    pub wrong: u64,
    /// Here and not there, as they came after its last one.
    pub newer: u64,
    /// Here and not there, as the app did not read them.
    pub never_read: u64,
    /// Here from another file of the app's.
    pub of_another_file: u64,
    /// Days of a model whose sums do not come out even with all of these.
    pub uneven: u64,
}

impl Requests {
    pub fn holds(&self) -> bool {
        self.missing == 0 && self.wrong == 0 && self.uneven == 0
    }

    /// Rows that are here as they are there.
    pub fn same(&self) -> u64 {
        let left: u64 = self.left.values().sum();
        self.there - (self.otherwise + left + self.missing + self.wrong).min(self.there)
    }
}

/// Requests, each kind of token, and how many of those that were written were thought.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts(pub [i64; 7]);

impl Counts {
    /// All but the thinking. An older app did not know of it, so there can be more here.
    fn plain(&self) -> &[i64] {
        &self.0[..6]
    }

    /// The five kinds of tokens.
    pub fn tokens(&self) -> &[i64] {
        &self.0[1..6]
    }

    fn thinking(&self) -> i64 {
        self.0[6]
    }

    fn says_all_of(&self, other: &Self) -> bool {
        self.plain() == other.plain() && self.thinking() >= other.thinking()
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

pub type Group<D> = (D, Option<String>);

/// What the store answers for each day and model.
pub fn here(store: &dyn Store, zone: Zone) -> Result<BTreeMap<Group<Day>, (Counts, f64, u64)>> {
    let query = UsageQuery {
        filter: Filter {
            providers: Some(BTreeSet::from([provider()])),
            ..Filter::default()
        },
        span: None,
        grain: Grain::Day,
        zone,
        by: vec![Dim::Model],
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
        let model = row.by.into_iter().next().flatten();
        Some((
            (day, model),
            (counts, usage.cost.0 as f64 / 1e9, usage.unpriced),
        ))
    });
    Ok(rows.collect())
}

fn there(old: &OldStore) -> Result<BTreeMap<Group<Day>, Counts>> {
    let mut groups = BTreeMap::new();
    let sql = format!(
        "SELECT {} / {DAY_MS}, ZMODEL, count(*), sum(ZINPUTTOKENS), sum(ZOUTPUTTOKENS), \
         sum(ZCACHEREADTOKENS), sum(ZCACHECREATION5MTOKENS), sum(ZCACHECREATION1HTOKENS), \
         sum({}) FROM {} WHERE ZSAMPLEDAT IS NOT NULL GROUP BY 1, 2",
        ms_of("ZSAMPLEDAT"),
        old.column(&REQUESTS, "ZTHINKINGTOKENS"),
        REQUESTS.name
    );
    old.each(&sql, [], |row| {
        let mut counts = [0; 7];
        for (count, column) in counts.iter_mut().zip(2..) {
            *count = int(row, column)?.unwrap_or(0);
        }
        let group = (Day(int(row, 0)?.unwrap_or(0)), filled(row, 1)?);
        *groups.entry(group).or_insert(Counts::default()) += Counts(counts);
        Ok(true)
    })?;
    Ok(groups)
}

fn day_of(at: UtcMs) -> Day {
    Day(at.0.div_euclid(DAY_MS))
}

/// What one row or one request says, without its ids.
struct Said {
    at: UtcMs,
    model: Option<String>,
    counts: Counts,
    source: Source,
    /// Never what is only from the old store. So if it is, somebody else knew the end.
    finished: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Transcript,
    OldStore,
    Another,
}

impl Said {
    fn of(request: &Request) -> Self {
        Self {
            at: request.at,
            model: request.model.as_ref().map(ToString::to_string),
            counts: Counts::from(&request.tokens),
            finished: request.finished,
            source: match request.source.as_str() {
                TRANSCRIPT => Source::Transcript,
                SOURCE => Source::OldStore,
                _ => Source::Another,
            },
        }
    }

    fn group(&self) -> Group<Day> {
        (day_of(self.at), self.model.clone())
    }

    /// Whether it says what the row does. A transcript may know more.
    fn is_same(&self, row: &Self) -> bool {
        let is_exact = self.source == Source::Transcript || self.counts == row.counts;
        is_exact
            && (self.at, &self.model) == (row.at, &row.model)
            && self.counts.says_all_of(&row.counts)
    }
}

pub fn check(old: &OldStore, store: &dyn Store) -> Result<Requests> {
    let (there, here) = (there(old)?, here(store, Zone::utc())?);
    let mut found = Requests::default();
    let sql = format!(
        "SELECT count(*), max({}) FROM {}",
        ms_of("ZSAMPLEDAT"),
        REQUESTS.name
    );
    let mut last = UtcMs(i64::MIN);
    old.each(&sql, [], |row| {
        found.there = int(row, 0)?.unwrap_or(0).unsigned_abs();
        last = UtcMs(int(row, 1)?.unwrap_or(i64::MIN));
        Ok(true)
    })?;

    // Only what differs is looked at one by one.
    let mut days: BTreeMap<Day, i64> = BTreeMap::new();
    let groups: BTreeSet<_> = there.keys().chain(here.keys()).collect();
    for group in groups {
        let there = there.get(group).copied().unwrap_or_default();
        let here = here
            .get(group)
            .map(|(counts, ..)| *counts)
            .unwrap_or_default();
        if !here.says_all_of(&there) {
            *days.entry(group.0).or_default() += there.0[0] + here.0[0];
        }
    }
    let undated = there_undated(old)?;
    if days.is_empty() && undated == 0 {
        return Ok(found);
    }

    let known = Known::read(store)?;
    let some = days.into_iter().collect::<Vec<_>>();
    let mut part = BTreeSet::new();
    let mut size = 0;
    for (index, (day, requests)) in some.iter().enumerate() {
        part.insert(*day);
        size += requests;
        if size >= AT_ONCE || index + 1 == some.len() {
            let part = std::mem::take(&mut part);
            size = 0;
            one_by_one(old, store, &known, &part, last, (&there, &here), &mut found)?;
        }
    }
    if undated > 0 {
        *found.left.entry(Why::Unreadable).or_default() += undated;
    }
    Ok(found)
}

/// Rows that are in no day.
fn there_undated(old: &OldStore) -> Result<u64> {
    let sql = format!(
        "SELECT count(*) FROM {} WHERE ZSAMPLEDAT IS NULL",
        REQUESTS.name
    );
    let mut count = 0;
    old.each(&sql, [], |row| {
        count = int(row, 0)?.unwrap_or(0).unsigned_abs();
        Ok(true)
    })?;
    Ok(count)
}

type Sums<'a> = (
    &'a BTreeMap<Group<Day>, Counts>,
    &'a BTreeMap<Group<Day>, (Counts, f64, u64)>,
);

/// Every row of these days, and every request here. Two copies of one request can be on two
/// sides of a midnight, so the days around them are looked at too, and what belongs to
/// those is left to them.
fn one_by_one(
    old: &OldStore,
    store: &dyn Store,
    known: &Known,
    days: &BTreeSet<Day>,
    last: UtcMs,
    (there, here): Sums,
    found: &mut Requests,
) -> Result<()> {
    let is_near = |day: Day| (-1..=1).any(|by| days.contains(&Day(day.0 + by)));
    let mut copies: HashMap<_, Vec<Request>> = HashMap::new();
    every_request(store, |request| {
        if is_near(day_of(request.at)) && request.provider == provider() {
            copies.entry(request.group()).or_default().push(request);
        }
    })?;
    let mut counted: HashMap<u64, Said> = HashMap::new();
    for request in copies.into_values().flat_map(settle) {
        counted.insert(number(&request, None), Said::of(&request));
    }

    let mut ours: BTreeMap<Group<Day>, Counts> = BTreeMap::new();
    for said in counted.values() {
        *ours.entry(said.group()).or_default() += said.counts;
    }
    let mut theirs: BTreeMap<Group<Day>, Counts> = BTreeMap::new();
    // Of those without a key. A key is there once.
    let mut seen: HashSet<u64> = HashSet::new();
    samples(old, i64::MIN, store.id(), |sample| {
        let Some(at) = sample.at.filter(|at| is_near(day_of(*at))) else {
            return Ok(true);
        };
        let [input, output, cache_read, cache_5m, cache_1h] =
            sample.counts.map(|count| count.unwrap_or(0));
        let thinking = sample.thinking.unwrap_or(0);
        let row = Said {
            at,
            model: sample.model,
            counts: Counts([1, input, output, cache_read, cache_5m, cache_1h, thinking]),
            source: Source::OldStore,
            finished: false,
        };
        *theirs.entry(row.group()).or_default() += row.counts;
        let is_mine = days.contains(&day_of(at));
        let made = match sample.made {
            Ok(made) => made,
            Err(why) => {
                *found.left.entry(why).or_default() += u64::from(is_mine);
                return Ok(true);
            }
        };
        let here = counted.remove(&number(&made.request, None));
        if !is_mine {
            return Ok(true);
        }
        let is_first = !made.has_no_key || seen.insert(number(&made.request, None));
        match (made.taken(known), here) {
            (Taken::Left(why), None) => *found.left.entry(why).or_default() += 1,
            (_, None) if !is_first => *found.left.entry(Why::Twice).or_default() += 1,
            (_, None) => found.missing += 1,
            (_, Some(here)) if here.is_same(&row) => {}
            (_, Some(here)) if here.source == Source::Transcript || here.finished => {
                found.otherwise += 1;
            }
            (_, Some(_)) => found.wrong += 1,
        }
        Ok(true)
    })?;
    for said in counted
        .values()
        .filter(|said| days.contains(&day_of(said.at)))
    {
        match said.source {
            Source::OldStore => found.of_another_file += 1,
            _ if said.at > last => found.newer += 1,
            _ => found.never_read += 1,
        }
    }

    let groups = there
        .keys()
        .chain(here.keys())
        .filter(|(day, _)| days.contains(day));
    let groups: BTreeSet<_> = groups.collect();
    for group in groups {
        let sums = here
            .get(group)
            .map(|(counts, ..)| *counts)
            .unwrap_or_default();
        let is_ours = sums == ours.get(group).copied().unwrap_or_default();
        let sums = there.get(group).copied().unwrap_or_default();
        let is_theirs = sums == theirs.get(group).copied().unwrap_or_default();
        found.uneven += u64::from(!is_ours || !is_theirs);
    }
    Ok(())
}
