//! What rules worked out elsewhere said: a network, or a simulation run by another program,
//! whose answers are handed in, as nothing here runs them. Where a rule's value is handed in,
//! it is read where the rule would have been worked out, and the rule is scored as any other.
//! Where none is, the rule has nothing to say there, and is not scored ([`crate::Answer::had`]).
//!
//! Each value says which model said it and of what weights, so that a record can tell one
//! model's misses from another's.
//!
//! Values are of an account, not of a place among the series: the series of a kind can come in
//! another order once they are read again. And of the window by when it resets, matched as a
//! cycle is (`pacer_domain::same_cycle`, correctness rule 9): a server says the moment again
//! with each answer, and it moves by milliseconds.

use std::collections::BTreeMap;

use pacer_domain::{AccountId, UtcMs, same_cycle};

use crate::{CHOSEN_FROM, DAY_MS, MINUTE_MS, Rule};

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

/// By rule, and the moment the window resets as whoever handed it in had it.
type ByWindow<T> = BTreeMap<(Rule, i64), Vec<T>>;

/// Of each rule worked out elsewhere: what it said of each account's limit, by the moment its
/// window resets (as its first reading said it, [`crate::Moment::resets`]) and the moment of
/// the grid; and, of a window still open, when.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Foreign {
    rules: Vec<Rule>,
    graded: BTreeMap<AccountId, ByWindow<(usize, Value)>>,
    /// The oldest first.
    live: BTreeMap<AccountId, ByWindow<(i64, Value)>>,
}

impl Foreign {
    /// Nothing worked out elsewhere.
    pub const NONE: Self = Self {
        rules: Vec::new(),
        graded: BTreeMap::new(),
        live: BTreeMap::new(),
    };

    /// Of `rules`, which are then never worked out here. Not of [`Rule::Picked`] or
    /// [`Rule::Chosen`], which pick from the others, nor of those they pick from
    /// ([`CHOSEN_FROM`]), which are to have an answer wherever they can be picked: those are
    /// left out.
    pub fn of(rules: &[Rule]) -> Self {
        let mut rules: Vec<Rule> = rules
            .iter()
            .copied()
            .filter(|rule| !matches!(rule, Rule::Picked | Rule::Chosen))
            .filter(|rule| !CHOSEN_FROM.contains(rule))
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

    /// What `rule` said of `account`'s window that resets at `resets`, at moment `nth` of the
    /// grid. Of a rule it is not of, nothing.
    pub fn add_graded(
        &mut self,
        rule: Rule,
        account: &AccountId,
        resets: UtcMs,
        nth: usize,
        value: Value,
    ) {
        if self.answers(rule) {
            let of = self.graded.entry(account.clone()).or_default();
            let said = of.entry((rule, resets.0)).or_default();
            said.retain(|(moment, _)| *moment != nth);
            said.push((nth, value));
        }
    }

    /// What `rule` said at `at` of `account`'s window still open.
    pub fn add_live(
        &mut self,
        rule: Rule,
        account: &AccountId,
        resets: UtcMs,
        at: UtcMs,
        value: Value,
    ) {
        if !self.answers(rule) {
            return;
        }
        let of = self.live.entry(account.clone()).or_default();
        let said = of.entry((rule, resets.0)).or_default();
        let after = said.partition_point(|(when, _)| *when <= at.0);
        said.insert(after, (at.0, value));
    }

    /// Of `account`'s window of `length_ms` that resets at `resets`: what was handed in of it,
    /// by every moment of reset said of the same cycle, the nearest first.
    fn of_window<'a, T>(
        said: &'a BTreeMap<AccountId, ByWindow<T>>,
        rule: Rule,
        account: &AccountId,
        resets: i64,
        length_ms: i64,
    ) -> Vec<&'a [T]> {
        let Some(of) = said.get(account) else {
            return vec![];
        };
        let half = length_ms / 2;
        let near = (rule, resets.saturating_sub(half))..=(rule, resets.saturating_add(half));
        let mut found: Vec<(u64, &[T])> = of
            .range(near)
            .filter(|((_, said), _)| same_cycle(Some(UtcMs(*said)), UtcMs(resets), length_ms))
            .map(|((_, said), values)| (said.abs_diff(resets), values.as_slice()))
            .collect();
        found.sort_by_key(|(apart, _)| *apart);
        found.into_iter().map(|(_, values)| values).collect()
    }

    /// At moment `nth` of the grid.
    pub(crate) fn graded(
        &self,
        rule: Rule,
        account: &AccountId,
        resets: i64,
        length_ms: i64,
        nth: usize,
    ) -> Option<&Value> {
        let windows = Self::of_window(&self.graded, rule, account, resets, length_ms);
        windows.into_iter().find_map(|said| {
            let (_, value) = said.iter().find(|(moment, _)| *moment == nth)?;
            Some(value)
        })
    }

    /// At `now`: the newest said by then, if it is no older than [`FRESH_MS`], or
    /// [`FRESH_LONG_MS`] of a window of a day or longer, and was said after the window last
    /// fell by then: what was said of the level before it was given back is of another.
    pub(crate) fn live(
        &self,
        rule: Rule,
        account: &AccountId,
        resets: i64,
        length_ms: i64,
        now: i64,
        fell: Option<i64>,
    ) -> Option<&Value> {
        let windows = Self::of_window(&self.live, rule, account, resets, length_ms);
        let newest = windows
            .into_iter()
            .filter_map(|said| {
                let by_then = said.partition_point(|(when, _)| *when <= now);
                said.get(by_then.checked_sub(1)?)
            })
            .max_by_key(|(at, _)| *at);
        let (at, value) = newest?;
        let fresh = if length_ms < DAY_MS {
            FRESH_MS
        } else {
            FRESH_LONG_MS
        };
        let since_fall = fell
            .filter(|fell| *fell <= now)
            .is_none_or(|fell| *at >= fell);
        (now - at <= fresh && since_fall).then_some(value)
    }

    /// What it takes, in bytes: about, as a map's own nodes are not counted.
    pub fn bytes(&self) -> usize {
        fn of<T>(said: &BTreeMap<AccountId, ByWindow<T>>) -> usize {
            said.iter()
                .map(|(account, windows)| {
                    let values = windows.values().map(|it| it.capacity() * size_of::<T>());
                    account.as_str().len()
                        + windows.len() * size_of::<((Rule, i64), Vec<T>)>()
                        + values.sum::<usize>()
                })
                .sum()
        }
        size_of::<Self>()
            + self.rules.capacity() * size_of::<Rule>()
            + of(&self.graded)
            + of(&self.live)
    }
}
