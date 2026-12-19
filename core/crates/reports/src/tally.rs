//! What is counted from one daily message to the next.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::bands;
use crate::notes::Ran;
use crate::words::{Command, PauseEnd, Timed};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    /// How often a daemon was started.
    pub starts: u64,
    /// By the code each ended with.
    pub commands: BTreeMap<Command, BTreeMap<u8, u64>>,
    pub pauses: BTreeMap<PauseEnd, u64>,
    pub times: BTreeMap<Timed, Times>,
    /// In megabytes: now, and the most it ever was.
    pub memory: Option<(u64, u64)>,
    /// Crashes noted, also those that were not told because there were too many.
    pub crashes: u64,
}

impl Tally {
    pub fn ran(&mut self, ran: &Ran) {
        let codes = self.commands.entry(ran.command).or_default();
        *codes.entry(ran.exit).or_default() += 1;
        let timed = Timed::of(ran.command.word());
        if let Some(ms) = ran.ms.filter(|_| !timed.is_other()) {
            self.time(timed, ms);
        }
    }

    pub fn time(&mut self, what: Timed, ms: u64) {
        self.times.entry(what).or_default().add(ms);
    }

    pub fn add(&mut self, more: Self) {
        self.starts += more.starts;
        self.crashes += more.crashes;
        for (command, codes) in more.commands {
            let mine = self.commands.entry(command).or_default();
            add_up(mine, codes);
        }
        add_up(&mut self.pauses, more.pauses);
        for (what, times) in more.times {
            add_up(&mut self.times.entry(what).or_default().0, times.0);
        }
        // The later one says how it is now.
        self.memory = match (self.memory, more.memory) {
            (Some((_, most)), Some((now, more))) => Some((now, most.max(more))),
            (mine, more) => more.or(mine),
        };
    }
}

fn add_up<K: Ord>(sums: &mut BTreeMap<K, u64>, more: BTreeMap<K, u64>) {
    for (key, count) in more {
        *sums.entry(key).or_default() += count;
    }
}

/// How often something took how long, as powers of two of milliseconds. So a thousand runs
/// take no more room than ten, and two days can be added up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Times(BTreeMap<u64, u64>);

impl Times {
    pub fn add(&mut self, ms: u64) {
        *self.0.entry(bands::power_of_two(ms)).or_default() += 1;
    }

    fn count(&self) -> u64 {
        self.0.values().sum()
    }

    /// The time that this many of a hundred did not take longer than.
    fn within(&self, percent: u64) -> u64 {
        let wanted = (self.count() * percent).div_ceil(100);
        let mut seen = 0;
        let found = self.0.iter().find(|(_, count)| {
            seen += **count;
            seen >= wanted
        });
        found.map_or(0, |(ms, _)| *ms)
    }

    pub fn told(&self) -> Value {
        json!({ "half": self.within(50), "most": self.within(95), "all": self.within(100) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_told_by_how_many_took_no_longer() {
        let mut times = Times::default();
        (0..90).for_each(|_| times.add(12));
        (0..9).for_each(|_| times.add(200));
        times.add(9_000);
        let expected = json!({ "half": 16, "most": 256, "all": 16_384 });
        assert_eq!(times.told(), expected);
        assert_eq!(Times::default().told()["all"], 0);
        let text = serde_json::to_string(&times).unwrap();
        assert_eq!(serde_json::from_str::<Times>(&text).unwrap(), times);
    }

    #[test]
    fn two_tallies_are_one() {
        let mut one = Tally {
            starts: 1,
            memory: Some((20, 80)),
            ..Tally::default()
        };
        one.time(Timed::of("catch-up"), 100);
        let mut other = Tally {
            starts: 1,
            memory: Some((30, 40)),
            ..Tally::default()
        };
        other.time(Timed::of("catch-up"), 100);
        one.add(other);
        assert_eq!((one.starts, one.memory), (2, Some((30, 80))));
        assert_eq!(one.times[&Timed::of("catch-up")].count(), 2);
        one.add(Tally::default());
        assert_eq!(one.memory, Some((30, 80)));
    }

    #[test]
    fn a_run_is_counted_by_its_code_and_only_some_are_timed() {
        let mut tally = Tally::default();
        for (command, exit) in [("gate", 0), ("gate", 10), ("gate", 0), ("doctor", 1)] {
            tally.ran(&Ran {
                command: Command::of(command),
                exit,
                ms: Some(5),
            });
        }
        let text = serde_json::to_value(&tally).unwrap();
        let expected = json!({ "gate": { "0": 2, "10": 1 }, "doctor": { "1": 1 } });
        assert_eq!(text["commands"], expected);
        assert_eq!(text["times"], json!({ "gate": { "8": 3 } }));
        assert_eq!(serde_json::from_value::<Tally>(text).unwrap(), tally);
    }
}
