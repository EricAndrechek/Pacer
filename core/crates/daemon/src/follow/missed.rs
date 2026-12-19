//! What agents told by themselves and nobody understood. A message is gone once it was
//! read, so what is to be said of it is gathered here, for the store to keep like what a
//! transcript has.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{ProviderId, Slot, SourceId, UtcMs};
use pacer_ports::{Gap, Gaps, Missed, Why};

/// As long as this, what comes is one thing for the store, which is written anew each time.
/// So one thing is never long, and a year of them is a few for each hour of work.
const TOGETHER: i64 = 15 * 60 * 1000;

/// More different ones than this, as while nothing can be stored, say nothing more.
const MOST: usize = 1000;

/// No more names than this in one: a few say that something is new.
const MOST_NAMES: usize = 16;
const MORE_NAMES: &str = "(more tokens)";

type Of = BTreeMap<(Slot, Why, Option<String>), u64>;

#[derive(Default)]
pub struct Gathered {
    /// When the first of it came. This is its name in the store, as after a restart
    /// something else is gathered.
    began: Option<UtcMs>,
    of: BTreeMap<(SourceId, ProviderId), Of>,
    /// The store does not have all of it.
    is_new: bool,
}

impl Gathered {
    pub fn add(&mut self, now: UtcMs, missed: Vec<(SourceId, Missed)>) {
        if missed.is_empty() {
            return;
        }
        let began = self.began.map_or(i64::MIN, |began| began.0);
        let goes_on = (began..began.saturating_add(TOGETHER)).contains(&now.0);
        if !goes_on && !self.is_new {
            *self = Self {
                began: Some(now),
                ..Self::default()
            };
        }
        self.is_new = true;
        for (source, Missed { provider, gap, .. }) in missed {
            let of = self.of.entry((source, provider)).or_default();
            let key = (gap.at, one_of_a_few(of, gap.why), gap.client);
            if of.len() < MOST || of.contains_key(&key) {
                *of.entry(key).or_default() += gap.lines;
            }
        }
    }

    /// All of it, if the store does not have that yet.
    pub fn to_store(&self) -> Vec<Gaps> {
        let Some(began) = self.began.filter(|_| self.is_new) else {
            return vec![];
        };
        let gaps = self.of.iter().map(|((source, provider), of)| {
            let gaps = of.iter().map(|((at, why, client), lines)| Gap {
                at: *at,
                why: why.clone(),
                client: client.clone(),
                lines: *lines,
            });
            Gaps {
                provider: provider.clone(),
                source: source.clone(),
                item: began.0.to_string(),
                gone: true,
                gaps: gaps.collect(),
            }
        });
        gaps.collect()
    }

    pub fn is_stored(&mut self) {
        self.is_new = false;
    }
}

fn one_of_a_few(of: &Of, why: Why) -> Why {
    let Why::Uncounted(name) = why else {
        return why;
    };
    let names = of.keys().filter_map(|(_, why, _)| match why {
        Why::Uncounted(name) => Some(name.as_str()),
        _ => None,
    });
    let names: BTreeSet<_> = names.collect();
    let has_room = names.len() < MOST_NAMES || names.contains(name.as_str());
    Why::Uncounted(match has_room {
        true => name,
        false => MORE_NAMES.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: i64 = 1_797_595_200_000;

    fn missed(why: Why, at: i64) -> Vec<(SourceId, Missed)> {
        let gap = Gap {
            at: UtcMs(at).slot(),
            why,
            client: None,
            lines: 1,
        };
        let provider = ProviderId::new("agent-a");
        let missed = Missed {
            provider,
            gap,
            gone: true,
        };
        vec![(SourceId::new("words"), missed)]
    }

    fn lines(gathered: &Gathered) -> Vec<(String, Vec<u64>)> {
        let all = gathered.to_store().into_iter();
        let all = all.map(|it| (it.item, it.gaps.iter().map(|gap| gap.lines).collect()));
        all.collect()
    }

    #[test]
    fn what_comes_within_a_quarter_of_an_hour_is_one_thing() {
        let mut gathered = Gathered::default();
        gathered.add(UtcMs(NOON), vec![]);
        assert_eq!(lines(&gathered), []);
        for minute in [0, 1, 14] {
            let now = NOON + minute * 60_000;
            gathered.add(UtcMs(now), missed(Why::Unknown, NOON));
        }
        assert_eq!(lines(&gathered), [(NOON.to_string(), vec![3])]);
        gathered.is_stored();
        assert_eq!(lines(&gathered), []);
        // All of it again, as the store puts it in the place of what it had.
        gathered.add(UtcMs(NOON + 60_000), missed(Why::Unknown, NOON));
        assert_eq!(lines(&gathered), [(NOON.to_string(), vec![4])]);

        // As long as it is not stored nothing else begins.
        gathered.add(UtcMs(NOON + TOGETHER), missed(Why::Unknown, NOON));
        assert_eq!(lines(&gathered), [(NOON.to_string(), vec![5])]);
        // And then also when the clock went back.
        for now in [NOON + TOGETHER, NOON - 1] {
            gathered.is_stored();
            gathered.add(UtcMs(now), missed(Why::Unknown, NOON));
            assert_eq!(lines(&gathered), [(now.to_string(), vec![1])]);
        }
    }

    #[test]
    fn it_never_grows_without_end() {
        let mut gathered = Gathered::default();
        for n in 0..5000 {
            let why = Why::Uncounted(format!("new_{n}_tokens"));
            gathered.add(UtcMs(NOON), missed(why, NOON));
            gathered.add(UtcMs(NOON), missed(Why::Unknown, NOON + n * TOGETHER));
        }
        let [gaps] = &gathered.to_store()[..] else {
            panic!("one thing");
        };
        assert_eq!(gaps.gaps.len(), MOST);
        let names = gaps.gaps.iter().filter(|gap| gap.why != Why::Unknown);
        assert_eq!(names.count(), MOST_NAMES + 1);
    }
}
