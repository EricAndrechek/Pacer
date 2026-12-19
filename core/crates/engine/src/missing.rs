//! What was used and is in no answer, because this Pacer could not read it.
//!
//! The store knows it ([`pacer_ports::Gaps`]), so an answer says the same whoever took in
//! what is new. Two things are told apart: a line that a crash cut off happens, never heals
//! and says nothing about today, so only `pacer doctor` speaks of it. An agent that writes
//! in a new way goes on doing so, and the totals are too small until Pacer knows it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use pacer_domain::{ProviderId, Slot, SlotSpan, UtcMs, Zone};
use pacer_ports::{Bucket, Filter, Grain, Missed, Store, StoreResult, UsageQuery, Why};

/// Where to say that Pacer does not know something.
pub const ISSUES: &str = "https://github.com/EricAndrechek/Pacer/issues";

/// A last line without its end is still being written for this long after its file last
/// changed. After that, nobody goes on with it.
const YOUNG_MS: i64 = 60 * 60 * 1000;

/// No fewer lines than this say how an agent writes now.
const ENOUGH: u64 = 10;
/// One in so many lines may be known, and it is still nothing that is counted.
const ONE_IN: u64 = 20;

/// More names than this in a sentence say no more.
const NAMED: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missing {
    /// Lines that are broken: cut off by a crash or a full disk, or two in one.
    pub broken: Option<Lines>,
    /// What agents say in a way that this Pacer does not know. For each agent at most one
    /// about whole lines and one about numbers, in that order.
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
    /// All of it was deleted since, so an update cannot make it good.
    pub gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Lines that say what was used, and not how much as far as one can tell.
    Lines {
        /// Nearly every line since then is one of them.
        nothing_since: Option<UtcMs>,
    },
    /// Requests that are counted, but for the numbers by these names.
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
        let names = rest.iter().filter_map(|missed| match &missed.gap.why {
            Why::Uncounted(name) => Some(name.clone()),
            _ => None,
        });
        let names: BTreeSet<_> = names.collect();
        let numbers = rest.into_iter().filter(|missed| missed.gap.why.is_new());
        let numbers: Vec<_> = numbers.collect();
        if !lines.is_empty() {
            let since = nothing_since(store, agent, &all)?;
            // Of days before that some is counted.
            let is_asked = |since: &Slot| span.is_none_or(|span| *since < span.to);
            let nothing_since = since.filter(is_asked).map(Slot::start);
            unknown.extend(Unknown::of(agent, What::Lines { nothing_since }, &lines));
        }
        let what = What::Numbers(names.into_iter().collect());
        unknown.extend(Unknown::of(agent, what, &numbers));
    }
    Ok(Missing { broken, unknown })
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
    fn of(agent: &ProviderId, what: What, missed: &[&Missed]) -> Option<Self> {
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
        })
    }

    /// For people, with what they can do about it. `name` is what they call the agent.
    pub fn text(&self, name: &str, zone: &Zone) -> String {
        let of = match &self.clients[..] {
            [] => name.to_owned(),
            [only] => format!("{name} {only}"),
            [first, .., last] => format!("{name} {first} to {last}"),
        };
        let day = |at: UtcMs| zone.day_of(at);
        let mut text = match &self.what {
            What::Lines {
                nothing_since: Some(since),
            } => format!(
                "{of} writes what it uses in a way that this Pacer does not know, so nothing \
                 since {} is counted.",
                day(*since)
            ),
            What::Lines { .. } => {
                let (lines, are) = match self.lines.lines {
                    1 => ("One line".to_owned(), "is"),
                    more => (format!("{more} lines"), "are"),
                };
                format!(
                    "{lines} of {of} {are} of a kind that this Pacer does not know, {}, so what \
                     was used there is missing.",
                    self.days(zone)
                )
            }
            What::Numbers(names) => {
                let mut some = names.iter().take(NAMED).cloned().collect::<Vec<_>>();
                some.extend((names.len() > NAMED).then(|| "more".to_owned()));
                format!(
                    "{of} reports something that this Pacer does not count ({}), {}, so more was \
                     used than is shown.",
                    some.join(", "),
                    self.days(zone)
                )
            }
        };
        // Writing to a text cannot fail.
        let _ = match self.gone {
            true => write!(text, " Its transcripts are deleted, so that stays so."),
            false => write!(
                text,
                " Run `pacer update`. If it is still said then, tell us: {ISSUES}"
            ),
        };
        text
    }

    fn days(&self, zone: &Zone) -> String {
        let (first, last) = (zone.day_of(self.lines.since), zone.day_of(self.lines.until));
        match first == last {
            true => format!("on {first}"),
            false => format!("from {first} to {last}"),
        }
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
