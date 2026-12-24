//! What rules worked out elsewhere said: a network, or a simulation run by another program,
//! whose answers are handed in, as nothing here runs them. Where a rule's value is handed in,
//! it is read where the rule would have been worked out, and the rule is scored as any other.
//! Where none is, the rule has nothing to say there, and is not scored ([`crate::Answer::had`]).
//!
//! Each value says which model said it and of what weights, so that a record can tell one
//! model's misses from another's.

use std::collections::BTreeMap;

use crate::{DAY_MS, MINUTE_MS, Rule};

/// How old the newest value of an open window may be and still be what the rule says now: of
/// a 5-hour limit, and of a longer one.
const FRESH_MS: i64 = 5 * MINUTE_MS;
const FRESH_LONG_MS: i64 = 30 * MINUTE_MS;

/// One value, and what said it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Value {
    /// In percent of the limit, at its reset.
    pub percent: f64,
    /// The model's version.
    pub version: u32,
    /// A hash of its weights: none where it has none.
    pub weights: Option<[u8; 32]>,
}

/// Of each rule worked out elsewhere: what it said of each limit, by the place of its series
/// among those a [`crate::History`] is of, the moment its window resets (as its first reading
/// said it, [`crate::Moment::resets`]) and the moment of the grid; and, of a window still open,
/// when.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Foreign {
    rules: Vec<Rule>,
    graded: BTreeMap<(Rule, usize, i64, usize), Value>,
    live: BTreeMap<(Rule, usize, i64), Vec<(i64, Value)>>,
}

impl Foreign {
    /// Nothing worked out elsewhere.
    pub const NONE: Self = Self {
        rules: Vec::new(),
        graded: BTreeMap::new(),
        live: BTreeMap::new(),
    };

    /// Of `rules`, which are then never worked out here. Not of [`Rule::Picked`] or
    /// [`Rule::Chosen`], which pick from the others, and are left out.
    pub fn of(rules: &[Rule]) -> Self {
        let mut rules: Vec<Rule> = rules
            .iter()
            .copied()
            .filter(|rule| !matches!(rule, Rule::Picked | Rule::Chosen))
            .collect();
        rules.sort_unstable();
        rules.dedup();
        Self {
            rules,
            ..Self::NONE
        }
    }

    /// Whether `rule` is worked out elsewhere.
    pub fn answers(&self, rule: Rule) -> bool {
        self.rules.contains(&rule)
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// What `rule` said of the window of the series at `place` that resets at `resets`, at
    /// moment `nth` of the grid. Of a rule it is not of, nothing.
    pub fn add_graded(&mut self, rule: Rule, place: usize, resets: i64, nth: usize, value: Value) {
        if self.answers(rule) {
            self.graded.insert((rule, place, resets, nth), value);
        }
    }

    /// What `rule` said at `at` of the window still open.
    pub fn add_live(&mut self, rule: Rule, place: usize, resets: i64, at: i64, value: Value) {
        if !self.answers(rule) {
            return;
        }
        let said = self.live.entry((rule, place, resets)).or_default();
        let after = said.partition_point(|(when, _)| *when <= at);
        said.insert(after, (at, value));
    }

    /// At moment `nth` of the grid.
    pub(crate) fn graded(
        &self,
        rule: Rule,
        place: usize,
        resets: i64,
        nth: usize,
    ) -> Option<&Value> {
        self.graded.get(&(rule, place, resets, nth))
    }

    /// At `now`: the newest said by then, if it is no older than [`FRESH_MS`], or
    /// [`FRESH_LONG_MS`] of a window of a day or longer.
    pub(crate) fn live(
        &self,
        rule: Rule,
        place: usize,
        resets: i64,
        now: i64,
        length_ms: i64,
    ) -> Option<&Value> {
        let said = self.live.get(&(rule, place, resets))?;
        let (at, value) = said.get(
            said.partition_point(|(when, _)| *when <= now)
                .checked_sub(1)?,
        )?;
        let fresh = if length_ms < DAY_MS {
            FRESH_MS
        } else {
            FRESH_LONG_MS
        };
        (now - at <= fresh).then_some(value)
    }
}
