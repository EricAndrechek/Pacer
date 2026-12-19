//! What was used and is in no answer, because this Pacer could not read it.
//!
//! The store knows it ([`pacer_ports::Gaps`]), so an answer says the same whoever took in
//! what is new. Two things are told apart: a line that a crash cut off happens, never heals
//! and says nothing about today, so only `pacer doctor` speaks of it. An agent that writes
//! in a new way goes on doing so, and the totals are too small until Pacer knows it.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{ProviderId, Slot, SlotSpan, UtcMs, Zone};
use pacer_ports::{Bucket, Filter, Grain, Missed, Store, StoreResult, UsageQuery, Why};

/// A last line without its end is still being written for this long after its file last
/// changed. After that, nobody goes on with it.
const YOUNG_MS: i64 = 60 * 60 * 1000;

/// What an agent wrote within so long it writes still.
const LATELY_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// No fewer lines than this say how an agent writes now.
const ENOUGH: u64 = 10;
/// One in so many lines may be known, and it is still nothing that is counted.
const ONE_IN: u64 = 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missing {
    /// Lines that are broken: cut off by a crash or a full disk, or two in one.
    pub broken: Option<Lines>,
    /// What agents say in a way that this Pacer does not know. For each agent at most one
    /// of each kind of [`What`], in that order.
    pub unknown: Vec<Unknown>,
}

/// How many, and when the first and the last were written, to the quarter of an hour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    pub lines: u64,
    pub since: UtcMs,
    pub until: UtcMs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unknown {
    pub agent: ProviderId,
    pub what: What,
    pub lines: Lines,
    /// The versions of the agent that wrote them, if they say. In order.
    pub clients: Vec<String>,
    /// Nothing of it is there to be read again, as a transcript that was deleted or what an
    /// agent told once. So an update cannot make it good.
    pub gone: bool,
    /// The last of it is so new that more will come, and that an update can read.
    pub goes_on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Lines that say what was used, and not how much as far as one can tell.
    Lines {
        /// Nearly every line since then is one of them.
        nothing_since: Option<UtcMs>,
    },
    /// Requests that are counted, but for the tokens by these names.
    Tokens(Vec<String>),
    /// Numbers by these names about requests that are counted. They are new, and by their
    /// names no tokens, such as how long something took. Nothing is missing as far as one
    /// can tell.
    Numbers(Vec<String>),
}

/// What is missing in an answer about `span`, or about all there is.
pub fn missing(store: &dyn Store, span: Option<SlotSpan>, now: UtcMs) -> StoreResult<Missing> {
    let all = store.gaps()?.value;
    let is_asked = |missed: &&Missed| span.is_none_or(|span| span.contains(missed.gap.at));
    let asked: Vec<_> = all.iter().filter(is_asked).collect();
    let broken = asked.iter().filter(|missed| match missed.gap.why {
        Why::Broken => true,
        Why::Unfinished => missed.gap.at.start().0.saturating_add(YOUNG_MS) < now.0,
        Why::Unknown | Why::Uncounted(_) => false,
    });
    let broken = Lines::of(broken.copied());

    let mut unknown = Vec::new();
    let agents: BTreeSet<_> = asked.iter().map(|missed| &missed.provider).collect();
    for agent in agents {
        let of_it = |missed: &&&Missed| missed.provider == *agent;
        let of_it: Vec<&Missed> = asked.iter().filter(of_it).copied().collect();
        let (lines, rest): (Vec<_>, Vec<_>) =
            of_it.into_iter().partition(|it| it.gap.why == Why::Unknown);
        if !lines.is_empty() {
            let since = nothing_since(store, agent, &all)?;
            // Of days before that some is counted.
            let is_asked = |since: &Slot| span.is_none_or(|span| *since < span.to);
            let nothing_since = since.filter(is_asked).map(Slot::start);
            unknown.extend(Unknown::of(
                agent,
                What::Lines { nothing_since },
                &lines,
                now,
            ));
        }
        let (tokens, numbers): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .filter_map(|missed| Some((name(missed)?, missed)))
            .partition(|(name, _)| are_tokens(name));
        let tokens = names_and_where(tokens);
        unknown.extend(Unknown::of(agent, What::Tokens(tokens.0), &tokens.1, now));
        let numbers = names_and_where(numbers);
        unknown.extend(Unknown::of(
            agent,
            What::Numbers(numbers.0),
            &numbers.1,
            now,
        ));
    }
    Ok(Missing { broken, unknown })
}

/// Of a number that is not counted.
fn name(missed: &Missed) -> Option<&str> {
    match &missed.gap.why {
        Why::Uncounted(name) => Some(name),
        _ => None,
    }
}

/// Each name once, and all the places.
fn names_and_where<'a>(named: Vec<(&str, &'a Missed)>) -> (Vec<String>, Vec<&'a Missed>) {
    let (names, missed): (BTreeSet<_>, Vec<_>) = named.into_iter().unzip();
    (names.into_iter().map(str::to_owned).collect(), missed)
}

/// Whether a number by this name says that more was used. Decided here and not where it is
/// read: what is in the store stays as it was, and a later Pacer may know better.
fn are_tokens(name: &str) -> bool {
    // What was written to a cache and what each call of several used are tokens, also where
    // those fields hold something else than they did.
    let of_tokens = ["cache_creation", "iterations"];
    let mut parts = name.split('.');
    parts.any(|part| part.contains("tokens") || of_tokens.contains(&part))
}

impl Lines {
    fn of<'a>(missed: impl Iterator<Item = &'a Missed>) -> Option<Self> {
        let all = missed.map(|missed| {
            let at = missed.gap.at.start();
            Self {
                lines: missed.gap.lines,
                since: at,
                until: at,
            }
        });
        all.reduce(|one, other| Self {
            lines: one.lines.saturating_add(other.lines),
            since: one.since.min(other.since),
            until: one.until.max(other.until),
        })
    }
}

impl Unknown {
    /// Whether more was used than an answer shows. Else it is only good to know.
    pub fn is_use(&self) -> bool {
        match self.what {
            What::Lines { .. } | What::Tokens(_) => true,
            What::Numbers(_) => false,
        }
    }

    fn of(agent: &ProviderId, what: What, missed: &[&Missed], now: UtcMs) -> Option<Self> {
        let lines = Lines::of(missed.iter().copied())?;
        let clients = missed.iter().filter_map(|missed| missed.gap.client.clone());
        let mut clients: Vec<_> = clients.collect();
        clients.sort_by_cached_key(|client| by_number(client));
        clients.dedup();
        Some(Self {
            agent: agent.clone(),
            what,
            lines,
            clients,
            gone: missed.iter().all(|missed| missed.gone),
            goes_on: lines.until.0.saturating_add(LATELY_MS) > now.0,
        })
    }
}

/// 2.1.9 before 2.1.10.
fn by_number(version: &str) -> (Vec<u64>, String) {
    let numbers = version.split('.').map_while(|part| part.parse().ok());
    (numbers.collect(), version.to_owned())
}

/// Since when nearly nothing that `agent` writes is understood, if that is so now.
fn nothing_since(
    store: &dyn Store,
    agent: &ProviderId,
    all: &[Missed],
) -> StoreResult<Option<Slot>> {
    let mut unknown: BTreeMap<Slot, u64> = BTreeMap::new();
    let of_it = all.iter().filter(|missed| missed.provider == *agent);
    for missed in of_it.filter(|missed| missed.gap.why == Why::Unknown) {
        *unknown.entry(missed.gap.at).or_default() += missed.gap.lines;
    }
    let lines: u64 = unknown.values().sum();
    let (Some((first, _)), true) = (unknown.first_key_value(), lines >= ENOUGH) else {
        return Ok(None);
    };
    let rows = store.usage(&UsageQuery {
        filter: Filter {
            providers: Some([agent.clone()].into()),
            ..Filter::default()
        },
        span: Some(SlotSpan {
            from: *first,
            to: Slot(i64::MAX),
        }),
        grain: Grain::Slot,
        zone: Zone::utc(),
        by: vec![],
        ..UsageQuery::default()
    })?;
    let known = rows.value.into_iter().filter_map(|row| match row.bucket {
        // That there was a request is known of some whose use is not.
        Bucket::Slot(slot) => Some((slot, row.usage.tokens.output.reported)),
        _ => None,
    });
    Ok(since_when(&unknown, &known.collect()))
}

/// Goes back from the last line for as long as nearly all of them are unknown.
fn since_when(unknown: &BTreeMap<Slot, u64>, known: &BTreeMap<Slot, u64>) -> Option<Slot> {
    let slots: BTreeSet<_> = unknown.keys().chain(known.keys()).copied().collect();
    let (mut missed, mut counted, mut since) = (0, 0, None);
    for slot in slots.into_iter().rev() {
        let here = unknown.get(&slot).copied().unwrap_or(0);
        missed += here;
        counted += known.get(&slot).copied().unwrap_or(0);
        if missed + counted < ENOUGH {
            continue;
        }
        if counted * ONE_IN > missed + counted {
            break;
        }
        if here > 0 {
            since = Some(slot);
        }
    }
    since
}

#[cfg(test)]
mod tests;
