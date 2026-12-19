//! Every request, one by one, and the sums of each day and model.
//!
//! Millions of them have to be in memory at once for that, so of each there is only what
//! tells whether it is the same: some 40 bytes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::AddAssign;

use pacer_domain::{Day, Fact, ModelId, Request, TRANSCRIPT, Tokens, UtcMs, Zone, settle};
use pacer_ports::{Bucket, Dim, Filter, Grain, Store, UsageQuery};
use pacer_source_claude::provider;

use super::readings::Readings;
use crate::SOURCE;
use crate::error::Result;
use crate::known::{Known, every_fact, number};
use crate::old::{OldStore, REQUESTS, filled, int, ms_of};
use crate::requests::{Taken, Why, samples};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requests {
    /// Rows of the old file.
    pub there: u64,
    /// Of those, the ones that a transcript or telemetry tells otherwise. Their word counts.
    pub otherwise: u64,
    /// And those that a transcript tells the same, with another time of the same answer.
    pub moved: u64,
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
    /// Days of a model whose sums are not those of the requests that were compared.
    pub uneven: u64,
}

impl Requests {
    pub fn holds(&self) -> bool {
        self.missing == 0 && self.wrong == 0 && self.uneven == 0
    }

    /// Rows that are here as they are there.
    pub fn same(&self) -> u64 {
        let left: u64 = self.left.values().sum();
        self.there
            - (self.otherwise + self.moved + left + self.missing + self.wrong).min(self.there)
    }
}

/// Requests, each kind of token, and how many of those that were written were thought.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts(pub [i64; 7]);

impl Counts {
    /// All but the thinking.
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
pub fn counted(store: &dyn Store, zone: Zone) -> Result<BTreeMap<Group<Day>, (Counts, f64, u64)>> {
    let query = UsageQuery {
        filter: Filter {
            providers: Some(BTreeSet::from([provider()])),
            ..Filter::default()
        },
        grain: Grain::Day,
        zone,
        by: vec![Dim::Model],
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
        let model = row.by.into_iter().next().flatten();
        Some((
            (day, model),
            (counts, usage.cost.all().0 as f64 / 1e9, usage.unpriced),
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

/// What one row or one request says, in short.
#[derive(Clone, Copy)]
struct Said {
    at: UtcMs,
    /// Stands for the model and the five kinds of tokens.
    used: u64,
    thinking: i64,
    by: By,
}

/// Whose word it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Transcript,
    OldStore,
    /// Also when telemetry knew the end of what is else from the old store.
    Another,
}

impl Said {
    fn of(at: UtcMs, model: Option<&str>, counts: &Counts, by: By) -> Self {
        let mut hasher = DefaultHasher::new();
        (model, counts.plain()).hash(&mut hasher);
        Self {
            at,
            used: hasher.finish(),
            thinking: counts.thinking(),
            by,
        }
    }

    /// Nothing from the old store is ever finished. So if it is, somebody else knew the end.
    fn by(request: &Request) -> By {
        match request.source.as_str() {
            TRANSCRIPT => By::Transcript,
            SOURCE if !request.finished => By::OldStore,
            _ => By::Another,
        }
    }
}

type Days = BTreeMap<Group<Day>, Counts>;

/// What counts of every request here, by what tells them apart.
struct Here {
    requests: HashMap<u64, Said>,
    days: Days,
    known: Known,
}

impl Here {
    /// To go through a store takes long, so `readings` see theirs on the way.
    fn read(store: &dyn Store, readings: &mut Readings) -> Result<Self> {
        let mut here = Self {
            requests: HashMap::new(),
            days: Days::new(),
            known: Known::default(),
        };
        let is_ours = |request: &Request| request.provider == provider();
        // Nearly all have one copy. Only the others have to be put together, so that no more
        // of them than those are ever here as they are.
        let (mut once, mut often) = (HashSet::new(), HashSet::new());
        every_fact(store, |fact| match fact {
            Fact::Request(request) => {
                here.known.add(&request);
                let group = group(&request);
                if is_ours(&request) && !once.insert(group) {
                    often.insert(group);
                }
            }
            Fact::Limit(reading) => readings.see(&reading),
            _ => {}
        })?;
        drop(once);
        let mut copies: HashMap<_, Vec<Request>> = HashMap::new();
        every_fact(store, |fact| match fact {
            Fact::Request(request) if !is_ours(&request) => {}
            Fact::Request(request) if often.contains(&group(&request)) => {
                copies.entry(request.group()).or_default().push(request);
            }
            Fact::Request(request) => here.count(&request),
            _ => {}
        })?;
        for request in copies.into_values().flat_map(settle) {
            here.count(&request);
        }
        Ok(here)
    }

    fn count(&mut self, request: &Request) {
        let counts = Counts::from(&request.tokens);
        let model = request.model.as_ref().map(ModelId::as_str);
        let said = Said::of(request.at, model, &counts, Said::by(request));
        self.requests.insert(number(request, None), said);
        add(&mut self.days, request.at, model, counts);
    }
}

fn group(request: &Request) -> u64 {
    let mut hasher = DefaultHasher::new();
    request.group().hash(&mut hasher);
    hasher.finish()
}

fn add(days: &mut Days, at: UtcMs, model: Option<&str>, counts: Counts) {
    let day = Day(at.0.div_euclid(DAY_MS));
    *days.entry((day, model.map(str::to_owned))).or_default() += counts;
}

pub fn check(old: &OldStore, store: &dyn Store, readings: &mut Readings) -> Result<Requests> {
    let mut here = Here::read(store, readings)?;
    let mut found = Requests::default();
    let mut theirs = Days::new();
    let mut last = UtcMs(i64::MIN);
    // Of those without a key. A key is there once.
    let mut seen: HashSet<u64> = HashSet::new();
    samples(old, i64::MIN, store.id(), |sample| {
        found.there += 1;
        let [input, output, cache_read, cache_5m, cache_1h] =
            sample.counts.map(|count| count.unwrap_or(0));
        let thinking = sample.thinking.unwrap_or(0);
        let counts = Counts([1, input, output, cache_read, cache_5m, cache_1h, thinking]);
        if let Some(at) = sample.at {
            last = last.max(at);
            add(&mut theirs, at, sample.model.as_deref(), counts);
        }
        let (Some(at), Ok(made)) = (sample.at, &sample.made) else {
            let why = sample.made.err().unwrap_or(Why::Unreadable);
            *found.left.entry(why).or_default() += 1;
            return Ok(true);
        };
        let row = Said::of(at, sample.model.as_deref(), &counts, By::OldStore);
        let name = number(&made.request, None);
        let is_first = !made.has_no_key || seen.insert(name);
        match (made.taken(&here.known), here.requests.remove(&name)) {
            (Taken::Left(why), None) => *found.left.entry(why).or_default() += 1,
            (_, None) if !is_first => *found.left.entry(Why::Twice).or_default() += 1,
            (_, None) => found.missing += 1,
            (_, Some(here)) => found.compare(&row, &here),
        }
        Ok(true)
    })?;
    for said in here.requests.values() {
        match said.by {
            By::OldStore => found.of_another_file += 1,
            _ if said.at > last => found.newer += 1,
            _ => found.never_read += 1,
        }
    }
    // What was looked at one by one has to be all that the two count, or it says nothing.
    let counted = counted(store, Zone::utc())?;
    let counted: Days = counted
        .into_iter()
        .map(|(group, (counts, ..))| (group, counts))
        .collect();
    found.uneven = uneven(&counted, &here.days) + uneven(&there(old)?, &theirs);
    Ok(found)
}

impl Requests {
    fn compare(&mut self, row: &Said, here: &Said) {
        let is_used = row.used == here.used;
        match here.by {
            By::OldStore => {
                let is_same = is_used && row.at == here.at && row.thinking == here.thinking;
                self.wrong += u64::from(!is_same);
            }
            // The app did not always know of thinking.
            _ if !is_used || row.thinking > here.thinking => self.otherwise += 1,
            _ => self.moved += u64::from(row.at != here.at),
        }
    }
}

/// How many days of a model are not the same in both.
fn uneven(one: &Days, other: &Days) -> u64 {
    let groups: BTreeSet<_> = one.keys().chain(other.keys()).collect();
    let uneven = groups.into_iter().filter(|group| {
        let of = |days: &Days| days.get(*group).copied().unwrap_or_default();
        of(one) != of(other)
    });
    uneven.count() as u64
}
