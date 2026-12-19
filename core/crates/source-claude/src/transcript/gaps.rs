//! What a transcript has in it and no request has, for [`pacer_ports::Gaps`].

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::Slot;
use pacer_ports::{Gap, Why};
use serde::{Deserialize, Serialize};

use super::source;
use crate::provider;

/// More than this in one transcript are kept by the day, and not by the quarter of an hour:
/// how far it was read is written down after every line, and they with it.
const MOST: usize = 400;
/// Quarters of an hour.
const DAY: i64 = 96;

/// No more names than this in one transcript: a few say that something is new, and a name
/// with an id in it would go on for ever.
const MOST_NAMES: usize = 16;
const MORE_NAMES: &str = "usage.(more)";

/// When, why and by which Claude Code, and how many lines.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<Kept>", into = "Vec<Kept>")]
pub struct Gaps(BTreeMap<(Slot, Why, Option<String>), u64>);

/// One of them as it is written down. The text at the end is the version.
#[derive(Serialize, Deserialize)]
struct Kept(i64, String, String, u64, Option<String>);

impl From<Gaps> for Vec<Kept> {
    fn from(Gaps(gaps): Gaps) -> Self {
        let kept = gaps.into_iter().map(|((Slot(at), why, client), lines)| {
            let (word, name) = why.parts();
            Kept(at, word.to_owned(), name.to_owned(), lines, client)
        });
        kept.collect()
    }
}

impl From<Vec<Kept>> for Gaps {
    /// Without those of a kind that only a newer version knows.
    fn from(kept: Vec<Kept>) -> Self {
        let gaps = kept.into_iter().filter_map(|kept| {
            let Kept(at, word, name, lines, client) = kept;
            Some(((Slot(at), Why::of(&word, &name)?, client), lines))
        });
        Self(gaps.collect())
    }
}

impl Gaps {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// One more line.
    pub fn add(&mut self, at: Slot, why: Why, client: Option<String>) {
        let why = match why {
            Why::Uncounted(name) => Why::Uncounted(self.one_of_a_few(name)),
            other => other,
        };
        *self.0.entry((at, why, client)).or_default() += 1;
        if self.0.len() > MOST {
            self.thin_out();
        }
    }

    fn one_of_a_few(&self, name: String) -> String {
        let names = self.0.keys().filter_map(|(_, why, _)| match why {
            Why::Uncounted(name) => Some(name),
            _ => None,
        });
        let names: BTreeSet<_> = names.collect();
        if names.len() >= MOST_NAMES && !names.contains(&name) {
            return MORE_NAMES.to_owned();
        }
        name
    }

    /// Those of the last day stay as they are.
    fn thin_out(&mut self) {
        let Some(((Slot(last), ..), _)) = self.0.last_key_value() else {
            return;
        };
        let last = *last;
        for ((Slot(at), why, client), lines) in std::mem::take(&mut self.0) {
            let at = if last - at < DAY {
                at
            } else {
                at - at.rem_euclid(DAY)
            };
            *self.0.entry((Slot(at), why, client)).or_default() += lines;
        }
    }

    /// The last line is looked at again, and can have its end by now.
    pub fn forget_unfinished(&mut self) {
        self.0.retain(|(_, why, _), _| *why != Why::Unfinished);
    }

    /// All there is to say of the transcript `item`.
    pub fn of(&self, item: &str) -> pacer_ports::Gaps {
        let gaps = self.0.iter().map(|((at, why, client), lines)| Gap {
            at: *at,
            why: why.clone(),
            client: client.clone(),
            lines: *lines,
        });
        pacer_ports::Gaps {
            provider: provider(),
            source: source(),
            item: item.to_owned(),
            gone: false,
            gaps: gaps.collect(),
        }
    }

    /// The same once it is deleted. What this version did not know is still missing then.
    /// About a broken line there is nothing more to say.
    pub fn of_gone(&self, item: &str) -> pacer_ports::Gaps {
        let mut left = self.of(item);
        left.gone = true;
        left.gaps.retain(|gap| gap.why.is_new());
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(gaps: &Gaps) -> u64 {
        gaps.0.values().sum()
    }

    #[test]
    fn they_come_back_as_they_were_written_down() {
        let mut gaps = Gaps::default();
        let unknown = || Why::Uncounted("usage.audio".into());
        gaps.add(Slot(7), Why::Broken, None);
        gaps.add(Slot(7), Why::Broken, None);
        gaps.add(Slot(9), unknown(), Some("2.1.0".into()));
        let written = serde_json::to_string(&gaps).unwrap();
        assert_eq!(
            written,
            r#"[[7,"broken","",2,null],[9,"uncounted","usage.audio",1,"2.1.0"]]"#
        );
        assert_eq!(serde_json::from_str::<Gaps>(&written).unwrap(), gaps);
        let newer = r#"[[7,"unheard of","",2,null],[9,"broken","",1,null]]"#;
        assert_eq!(lines(&serde_json::from_str(newer).unwrap()), 1);
    }

    #[test]
    fn however_many_there_are_they_stay_few_and_none_is_lost() {
        let mut gaps = Gaps::default();
        for slot in 0..10_000 {
            gaps.add(Slot(slot), Why::Unknown, None);
        }
        assert_eq!(lines(&gaps), 10_000);
        assert!(gaps.0.len() <= MOST);
        // What was last is known to the quarter of an hour.
        assert!((9_905..10_000).all(|at| gaps.0.contains_key(&(Slot(at), Why::Unknown, None))));
        for id in 0..1_000 {
            let name = format!("usage.id-{id}");
            gaps.add(Slot(10_000), Why::Uncounted(name), None);
        }
        let names = gaps.0.keys().filter(|(_, why, _)| *why != Why::Unknown);
        assert_eq!(names.count(), MOST_NAMES + 1);
        assert_eq!(lines(&gaps), 11_000);
    }
}
