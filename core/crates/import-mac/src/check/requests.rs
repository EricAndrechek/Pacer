//! Every request, one by one, and the sums of each day and model.
//!
//! Millions of them have to be in memory at once for that, so of each there is only what
//! tells whether it is the same: some 40 bytes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use pacer_domain::{AccountId, AccountLinks, Fact, ModelId, Request, UtcMs, settle};
use pacer_ports::Store;
use pacer_source_claude::{mac, provider};

use super::days::{Counts, Days};
use super::readings::Readings;
use super::several::{Several, counts_more, is_end, is_the_old_stores};
use crate::SOURCE;
use crate::error::Result;
use crate::known::{Known, every_fact, number};
use crate::old::OldStore;
use crate::requests::{Taken, Transcripts, Why, count, samples};
use crate::share;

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
    /// Of those that are told otherwise, the ones that count for less than the app had, though
    /// no transcript has the end of them.
    pub less: u64,
    /// Here, and counting for more than anybody says of them.
    pub more: u64,
    /// Days of a model and an account whose sums are not those of the requests that were
    /// compared.
    pub uneven: u64,
}

impl Requests {
    pub fn holds(&self) -> bool {
        self.is_sound() && self.unread() == 0
    }

    /// Whether all is as it should be that could be taken in.
    pub fn is_sound(&self) -> bool {
        let all = [self.missing, self.wrong, self.less, self.more, self.uneven];
        all == [0; 5]
    }

    /// Rows that a later import decides on.
    pub fn unread(&self) -> u64 {
        self.left.get(&Why::Unread).copied().unwrap_or(0)
    }

    /// Rows that are here as they are there.
    pub fn same(&self) -> u64 {
        let left: u64 = self.left.values().sum();
        self.there
            - (self.otherwise + self.moved + left + self.missing + self.wrong).min(self.there)
    }
}

/// Rows after which somebody is told how far it is.
const EVERY: u64 = 10_000;

/// What one row or one request says, in short.
#[derive(Clone, Copy)]
struct Said {
    at: UtcMs,
    /// Stands for the model and the five kinds of tokens.
    used: u64,
    has_tokens: bool,
    written: i64,
    thinking: i64,
    by: By,
}

/// Whose word it is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    /// A transcript's that has the end of it.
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
            has_tokens: counts.tokens().iter().any(|count| *count != 0),
            written: counts.written(),
            thinking: counts.thinking(),
            by,
        }
    }
}

/// What counts of every request here, by what tells them apart.
struct Here<'a> {
    requests: HashMap<u64, Said>,
    /// By [`group`].
    several: HashMap<u64, Several>,
    /// How many of those count for more than anybody says.
    more: u64,
    days: Days,
    known: Known,
    owners: &'a AccountLinks,
}

impl<'a> Here<'a> {
    /// To go through a store takes long, so `readings` see theirs on the way.
    fn read(
        store: &dyn Store,
        owners: &'a AccountLinks,
        readings: &mut Readings,
        how_far: &mut dyn FnMut(f64),
    ) -> Result<Self> {
        let mut here = Self {
            requests: HashMap::new(),
            several: HashMap::new(),
            more: 0,
            days: Days::default(),
            known: Known::default(),
            owners,
        };
        let is_ours = |request: &Request| request.provider == provider();
        // Nearly all have one copy. Only the others have to be put together, so that no more
        // of them than those are ever here as they are.
        let (mut once, mut often) = (HashSet::new(), HashSet::new());
        every_fact(
            store,
            &mut |share| how_far(0.5 * share),
            |fact| match fact {
                Fact::Request(request) => {
                    here.known.add(&request);
                    let group = group(&request);
                    if is_ours(&request) && !once.insert(group) {
                        often.insert(group);
                    }
                }
                Fact::Limit(reading) => readings.see(&reading),
                _ => {}
            },
        )?;
        drop(once);
        let mut copies: HashMap<_, Vec<Request>> = HashMap::new();
        every_fact(
            store,
            &mut |share| how_far(0.5 + 0.5 * share),
            |fact| match fact {
                Fact::Request(request) if !is_ours(&request) => {}
                Fact::Request(request) if often.contains(&group(&request)) => {
                    copies.entry(request.group()).or_default().push(request);
                }
                Fact::Request(request) => {
                    let by = match request.source.as_str() {
                        SOURCE => By::OldStore,
                        _ if is_end(&request) => By::Transcript,
                        _ => By::Another,
                    };
                    here.count(&request, by);
                }
                _ => {}
            },
        )?;
        for copies in copies.into_values() {
            let settled = settle(copies.clone());
            here.more += u64::from(counts_more(&copies, &settled));
            for request in &settled {
                let by = match is_the_old_stores(request, &copies) {
                    true => By::OldStore,
                    false => By::Another,
                };
                here.count(request, by);
            }
            let several = Several::of(&copies, &settled);
            here.several.insert(group(&copies[0]), several);
        }
        Ok(here)
    }

    fn count(&mut self, request: &Request, by: By) {
        let counts = Counts::from(&request.tokens);
        let model = request.model.as_ref().map(ModelId::as_str);
        let said = Said::of(request.at, model, &counts, by);
        self.requests.insert(number(request), said);
        let account = self.owners.account_of(request).map(AccountId::as_str);
        self.days.add(request.at, model, account, counts);
    }
}

fn group(request: &Request) -> u64 {
    let mut hasher = DefaultHasher::new();
    request.group().hash(&mut hasher);
    hasher.finish()
}

/// `before` is what the store counted before anything else of it was read. Another Pacer may
/// be storing what is new all the while.
pub fn check(
    old: &OldStore,
    (store, owners, before): (&dyn Store, &AccountLinks, &Days),
    read: Transcripts,
    readings: &mut Readings,
    how_far: &mut dyn FnMut(f64),
) -> Result<Requests> {
    let mut here = Here::read(store, owners, readings, &mut |share| how_far(0.75 * share))?;
    let of = count(old, i64::MIN)?;
    let mut found = Requests {
        more: here.more,
        ..Requests::default()
    };
    let mut theirs = Days::default();
    let mut last = UtcMs(i64::MIN);
    // Of those without a key. A key is there once.
    let mut seen: HashSet<u64> = HashSet::new();
    // The same few names for every row.
    let mut ids: HashMap<String, Option<AccountId>> = HashMap::new();
    samples(old, i64::MIN, store.id(), |sample| {
        found.there += 1;
        if found.there.is_multiple_of(EVERY) {
            how_far(0.75 + 0.25 * share(found.there, of));
        }
        let [input, output, cache_read, cache_5m, cache_1h] =
            sample.counts.map(|count| count.unwrap_or(0));
        let thinking = sample.thinking.unwrap_or(0);
        let counts = Counts([1, input, output, cache_read, cache_5m, cache_1h, thinking]);
        if let Some(at) = sample.at {
            last = last.max(at);
            let account = sample.account.and_then(|name| {
                let id = ids
                    .entry(name)
                    .or_insert_with_key(|name| mac::account(name));
                id.as_ref()
            });
            let account = account.map(AccountId::as_str);
            theirs.add(at, sample.model.as_deref(), account, counts);
        }
        let (Some(at), Ok(made)) = (sample.at, &sample.made) else {
            let why = sample.made.err().unwrap_or(Why::Unreadable);
            *found.left.entry(why).or_default() += 1;
            return Ok(true);
        };
        let row = Said::of(at, sample.model.as_deref(), &counts, By::OldStore);
        let name = number(&made.request);
        let is_first = !made.has_no_key || seen.insert(name);
        match (made.taken(&here.known, read), here.requests.remove(&name)) {
            (Taken::New | Taken::Left(Why::Unread), None) if !is_first => {
                *found.left.entry(Why::Twice).or_default() += 1;
            }
            (Taken::Left(why), None) => *found.left.entry(why).or_default() += 1,
            (_, None) => found.missing += 1,
            (_, Some(said)) => {
                found.compare(&row, &said);
                match here.several.get_mut(&group(&made.request)) {
                    Some(several) => several.see(name, &counts),
                    None => found.less += u64::from(said.is_less_than(&row)),
                }
            }
        }
        Ok(true)
    })?;
    let several = here.several.values();
    found.less += several.filter(|it| it.counts_less()).count() as u64;
    for said in here.requests.values() {
        match said.by {
            By::OldStore => found.of_another_file += 1,
            _ if said.at > last => found.newer += 1,
            _ => found.never_read += 1,
        }
    }
    // What was looked at one by one has to be all that the two count, or it says nothing.
    let there = Days::there(old)?;
    found.uneven = here.days.uneven(before, &Days::here(store)?) + theirs.uneven(&there, &there);
    Ok(found)
}

impl Said {
    /// Whether the app had more of it, and nobody here can say that this was the end.
    fn is_less_than(&self, row: &Self) -> bool {
        let is_less = row.written > self.written || (row.has_tokens && !self.has_tokens);
        is_less && self.by != By::Transcript
    }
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
