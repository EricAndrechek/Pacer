//! One limit after the other, from the readings of it.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::gate::{self, Belief, Counts, Reading, Told, Window, burn, names_match};
use pacer_domain::{
    Amount, LimitReading, LimitScope, ProviderId, SourceId, UtcMs, WindowKind, same_cycle,
};
use pacer_ports::{StoreResult, Views};

use super::logins::{Limit, SAME_MOMENT_MS, Teller, Whose, is_same_moment, length, limit, teller};
use super::name_of;
use super::owners::Owners;

const HOUR_MS: i64 = 3_600_000;
/// A refusal with no word on when it ends is tried again after this long: nobody but a
/// request can find out.
const REFUSED_MS: i64 = 15 * 60_000;

/// One limit of one login, as it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitNow {
    /// What to believe of it, as if one source had said all of it: the level and when it
    /// was read, the account and the label.
    pub reading: LimitReading,
    /// The same, as it is judged.
    pub window: Window,
    /// When the refusal that counts now is over, where it did not say when that is. Nothing that
    /// is stored tells of that moment.
    pub refusal_ends: Option<UtcMs>,
    /// The last level is of a window that is over, and all that is known of the next one is that
    /// it was refused: it is told as full.
    pub is_only_refused: bool,
    /// The numbers that its provider has for the model it counts, as far as they are known.
    numbers: BTreeSet<String>,
    /// What was said last of whether requests go through, until the window it is of is known
    /// ([`settled`]). None after that.
    word: Option<Box<Word>>,
}

/// The last word on whether requests go through. A statusline has none, nor has a list.
#[derive(Debug, Clone, PartialEq)]
struct Word {
    at: UtcMs,
    /// Whether a window is known that was open then: it said when that one ends, or a level did.
    was_open: bool,
    /// If it is that they do not and it still stands: the limit as if nothing else had been said
    /// of it.
    refusal: Option<(LimitReading, Window)>,
}

/// The window that a refusal is of, seen from the one that a level is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    Before,
    This,
    Next,
}

impl LimitNow {
    /// Whether `identity` is this limit's too, though it is not shown by that: a provider may
    /// only number what a limit counts until it is asked, and somebody can have said something
    /// of it before that, or after.
    pub fn is_also(&self, identity: &str) -> bool {
        let parts: Vec<_> = identity.split('|').collect();
        let [window, of, ""] = parts[..] else {
            return false;
        };
        // A number can be a part of a model's name, as 5 is. A name has a word in it.
        let is_letter = |byte: &u8| byte.is_ascii_alphabetic();
        let is_name = || of.as_bytes().windows(3).any(|it| it.iter().all(is_letter));
        let is_named_so = || match &self.window.counts {
            Counts::Models(models) => is_name() && are_all_of(models, of),
            Counts::Everything | Counts::SomeModel => false,
        };
        let reading = &self.reading;
        (reading.scope == LimitScope::Model && window == reading.window.as_str())
            && (self.numbers.contains(of) || reading.scope_is_number && is_named_so())
    }
}

/// The models that each number was ever seen with. An answer names the one it was for and
/// only numbers the others, which one belongs to for good.
type Models = BTreeMap<String, BTreeSet<String>>;

pub fn read(
    views: &dyn Views,
    agent: &ProviderId,
    now: UtcMs,
    owners: &Owners,
) -> StoreResult<Vec<LimitNow>> {
    let mut newest: BTreeMap<(&Whose, Limit, &SourceId), &LimitReading> = BTreeMap::new();
    for (reading, whose) in owners.readings() {
        newest.insert((whose, limit(reading), &reading.source), reading);
    }
    let there = newest.into_iter().filter(|((whose, _, _), reading)| {
        // A pool is not this login's alone, and no reset gives it back.
        let is_its = reading.scope != LimitScope::Pool;
        is_its && !is_forgotten(reading, now) && !is_gone(reading, whose, owners, now)
    });
    let limits: BTreeSet<_> = there.map(|((whose, limit, _), _)| (whose, limit)).collect();

    let models = models(views, agent, owners)?;
    let mut ranked = vec![];
    for (whose, limit) in limits {
        let history = owners.history(whose, &limit, now);
        let rank = limit.1 != LimitScope::Account;
        if let Some(limit) = standing(&history, whose, &models, now) {
            let window = &limit.window;
            ranked.push(((window.length_ms, rank, window.label.clone()), limit));
        }
    }
    ranked.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut found: Vec<LimitNow> = vec![];
    for (_, limit) in ranked {
        match found.iter_mut().find(|known| is_one(known, &limit)) {
            Some(known) => *known = together(known.clone(), limit),
            None => found.push(limit),
        }
    }
    let listed = listed(owners, now);
    let pair = |found: &[LimitNow]| {
        let mut numbered = 0..found.len();
        numbered.find_map(|nth| Some((only_name(found, nth, &listed, &models)?, nth)))
    };
    while let Some((named, numbered)) = pair(&found) {
        found[named] = together(found[named].clone(), found[numbered].clone());
        found.remove(numbered);
    }
    let mut found: Vec<_> = found.into_iter().map(settled).collect();
    tell_apart(&mut found);
    Ok(found)
}

fn models(views: &dyn Views, agent: &ProviderId, owners: &Owners) -> StoreResult<Models> {
    let told = owners.readings();
    let told = told.filter_map(|(reading, _)| reading.model_of_number());
    let mut models = Models::new();
    for known in views.limit_models()?.value.into_iter().chain(told) {
        if known.provider == *agent {
            models.entry(known.number).or_default().insert(known.model);
        }
    }
    Ok(models)
}

/// Whether two are one limit of one model, which one source names and another only
/// numbers: somebody has seen which model the number is of, and they end together, or one is
/// the next window of the other.
fn is_one(a: &LimitNow, b: &LimitNow) -> bool {
    let (name, number) = match a.reading.scope_is_number {
        true => (b, a),
        false => (a, b),
    };
    let is_its = match (&name.window.counts, &number.window.counts) {
        (Counts::Models(names), Counts::Models(models)) => {
            names.iter().any(|name| are_all_of(models, name))
        }
        _ => false,
    };
    let ends = end_together(a, b) || is_next(a, b) || is_next(b, a);
    is_name_and_number(a, b) && is_its && ends
}

/// Whether every model that a number was seen with is of that name. A limit can count a few
/// together. Under the name of one of them it would stop only that one, and the windows of an
/// account often end at the same moment, so that the end does not tell them apart.
fn are_all_of(models: &[String], name: &str) -> bool {
    !models.is_empty() && models.iter().all(|model| names_match(model, name))
}

/// Whether one of the two is named and the other numbered, of the same window of an account.
fn is_name_and_number(a: &LimitNow, b: &LimitNow) -> bool {
    let (one, two) = (&a.reading, &b.reading);
    let both = (one.scope == LimitScope::Model && two.scope == LimitScope::Model)
        && (&a.window.account, &one.window) == (&b.window.account, &two.window);
    both && one.scope_is_number != two.scope_is_number
}

fn end_together(a: &LimitNow, b: &LimitNow) -> bool {
    let ends = a.reading.resets.zip(b.reading.resets);
    ends.is_some_and(|(a, b)| is_same_moment(a, b))
}

/// Whether `limit` is the next window of `before`: it is open, and began after that one was
/// last read. So it is after a reset, of which a session tells within seconds, and whoever lists
/// all limits only when it is asked again; and where the provider gave a limit back early. One
/// that had begun by then was open beside the other, and is another limit. So is one of which
/// nobody knows when it began: two are better than a full one that is hidden.
fn is_next(limit: &LimitNow, before: &LimitNow) -> bool {
    let (next, old) = (&limit.reading, &before.reading);
    // What somebody says of a window after its end was read before that.
    let last_read = old.resets.map_or(old.at, |ended| ended.min(old.at));
    // The provider's clock said when it began, and this computer's when the other was read.
    let begun = next
        .begun()
        .map(|begun| UtcMs(begun.0.saturating_add(SAME_MOMENT_MS as i64)));
    let begun = begun.or(is_unused(limit).then_some(next.at));
    !limit.window.is_due() && begun.is_some_and(|begun| begun > last_read)
}

/// Whoever is asked for all limits says no time of reset of a window that nobody has used: it
/// begins with the first request.
fn is_unused(limit: &LimitNow) -> bool {
    let reading = &limit.reading;
    reading.is_asked() && reading.resets.is_none() && limit.window.percent == 0.0
}

/// The place in `found` of the limit that the one at `nth` is too, because it can be no
/// other, though nobody has seen which model its number is of: whoever lists all limits of
/// the account named one that it can be, and no other number is without a name.
///
/// It is worked out each time, and not kept as what is known of the number. So it holds no
/// longer than what it comes from.
fn only_name(
    found: &[LimitNow],
    nth: usize,
    listed: &[(&Whose, &LimitReading)],
    models: &Models,
) -> Option<usize> {
    let numbered = &found[nth];
    let account = &numbered.window.account;
    let is_nameless = |limit: &LimitNow| limit.window.counts == Counts::SomeModel;
    let is_its = |limit: &LimitNow| limit.window.account == *account;
    let numbers = found.iter().filter(|it| is_nameless(it) && is_its(it));
    let numbers = numbers.filter(|it| is_alike(&it.reading, &numbered.reading));
    let names = listed
        .iter()
        .filter(|(whose, _)| name_of(whose) == *account);
    let names = names.filter(|(_, it)| is_alike(it, &numbered.reading));
    let names: BTreeSet<Limit> = names.map(|(_, it)| limit(it)).collect();
    if !is_nameless(numbered) || numbers.count() != 1 || names.len() != 1 {
        return None;
    }
    let is_named = |it: &LimitNow| names.contains(&limit(&it.reading));
    // Not the next window of another: that would be a guess on a guess.
    let can_be = |it: &LimitNow| is_name_and_number(it, numbered) && end_together(it, numbered);
    let named = |it: &LimitNow| is_its(it) && is_named(it) && can_be(it);
    let named = found.iter().position(named)?;
    // What has another number, perhaps heard on another account, is another limit.
    let name = found[named].window.counts.names();
    let mut seen = models.values().flatten();
    (!seen.any(|model| names_match(model, &name))).then_some(named)
}

/// What was said last by each who lists all limits of an account: the server when it is asked
/// for them, and whoever hands that answer on. It is told to no session. What a session hears
/// leaves the names of other models out, or their limits.
fn listed(owners: &Owners, now: UtcMs) -> Vec<(&Whose, &LimitReading)> {
    let lists = || owners.readings().filter(|(it, _)| it.session.is_none());
    let mut last: BTreeMap<(&Whose, &SourceId), UtcMs> = BTreeMap::new();
    for (reading, whose) in lists() {
        last.insert((whose, &reading.source), reading.at); // the oldest comes first
    }
    let is_last = |it: &LimitReading, whose| last.get(&(whose, &it.source)) == Some(&it.at);
    let listed = lists().filter(|(it, whose)| is_last(it, whose) && !is_forgotten(it, now));
    listed.map(|(reading, whose)| (whose, reading)).collect()
}

/// Whether two can be the same limit, as far as their windows tell. One that does not say when
/// it ends can end at any time.
fn is_alike(a: &LimitReading, b: &LimitReading) -> bool {
    let of_models = a.scope == LimitScope::Model && b.scope == LimitScope::Model;
    let is_as_long = of_models && length(a) == length(b);
    let ends = a.resets.zip(b.resets);
    (a.window == b.window || is_as_long) && ends.is_none_or(|(a, b)| is_same_moment(a, b))
}

/// The name that stays, with what was said last. Of a window and the next one that is the next,
/// whoever spoke last: somebody can say again what stood before the reset.
fn together(mut a: LimitNow, mut b: LimitNow) -> LimitNow {
    let numbers = a.numbers.union(&b.numbers).cloned().collect();
    // Whichever way it was said, and whatever was said of levels since.
    let words = [a.word.take(), b.word.take()].into_iter().flatten();
    let word = words.max_by_key(|word| word.at);
    let is_one_window = end_together(&a, &b);
    let (named, other) = if a.reading.scope_is_number {
        (b, a)
    } else {
        (a, b)
    };
    let is_named_last = match (is_next(&named, &other), is_next(&other, &named)) {
        (true, false) => true,
        (false, true) => false,
        _ => named.reading.at >= other.reading.at,
    };
    let (last, before) = match is_named_last {
        true => (&named, &other),
        false => (&other, &named),
    };
    // Nothing that was said of a window holds of the next one.
    let before = is_one_window.then_some(before);
    let (binding, severity) = before
        .map(|it| (it.reading.binding, it.reading.severity.clone()))
        .unwrap_or_default();
    let last = LimitReading {
        binding: last.reading.binding.or(binding),
        severity: last.reading.severity.clone().or(severity),
        ..last.reading.clone()
    };
    let window = match is_named_last {
        true => named.window.clone(),
        false => other.window,
    };
    let (reading, window) = under(&named, last, window);
    LimitNow {
        reading,
        window,
        numbers,
        word,
        refusal_ends: None,
        is_only_refused: false,
    }
}

/// What was said of a limit, told by the name that `named` has.
fn under(named: &LimitNow, reading: LimitReading, window: Window) -> (LimitReading, Window) {
    let reading = LimitReading {
        scope_of: named.reading.scope_of.clone(),
        scope_is_number: named.reading.scope_is_number,
        label: named.reading.label.clone(),
        ..reading
    };
    let window = Window {
        id: named.window.id.clone(),
        label: named.window.label.clone(),
        counts: named.window.counts.clone(),
        ..window
    };
    (reading, window)
}

/// `limit` with the last word on its refusals, which is of the window that was open when it was
/// said. One of the window before is over with that. One of the next stands by itself: what is
/// known of the window that ended says nothing of it.
fn settled(mut limit: LimitNow) -> LimitNow {
    let Some(word) = limit.word.take() else {
        return limit;
    };
    let Some((reading, window)) = word.refusal else {
        return limit;
    };
    let until = reading.resets;
    let of = refused(&limit, word.at, word.was_open, until);
    match of {
        Refused::Before => {}
        Refused::This => {
            if limit.reading.resets.is_none() {
                limit.reading.resets = until;
                limit.window.resets_in = window.resets_in;
            }
        }
        Refused::Next => {
            (limit.reading, limit.window) = under(&limit, reading, window);
        }
    }
    let is_refusing = of != Refused::Before;
    limit.window.refusing = is_refusing;
    limit.is_only_refused = of == Refused::Next;
    let is_undated = is_refusing && until.is_none();
    limit.refusal_ends = is_undated.then(|| UtcMs(word.at.0 + REFUSED_MS));
    limit
}

/// Which window a refusal was of that came `at`, and said that it ends at `until`, if it did.
/// `limit` is what the levels have. It is judged by the times alone, and by no more than they
/// say: a refusal of the second before a reset is over at the reset, also where the clock here
/// is a second behind and it was the first one after it.
fn refused(limit: &LimitNow, at: UtcMs, was_open: bool, until: Option<UtcMs>) -> Refused {
    let reading = &limit.reading;
    let Some(resets) = reading.resets else {
        // Nobody had used it when it was listed, so whatever was full before that was given back.
        // Where none was known to be open, the refusal was of this one: a list has no word on it.
        let is_new = is_unused(limit) && reading.at > at && was_open;
        return if is_new {
            Refused::Before
        } else {
            Refused::This
        };
    };
    if let Some(until) = until {
        if is_same_moment(until, resets) {
            return Refused::This;
        }
        if until > resets {
            return Refused::Next;
        }
    }
    let has_begun = reading.begun().is_none_or(|begun| begun <= at);
    if resets <= at {
        Refused::Next
    } else if has_begun && same_cycle(until, resets, length(reading)) {
        Refused::This
    } else {
        Refused::Before
    }
}

/// Of a limit of one model that nobody can name. Its number says nothing to anyone, so it
/// is shown only where two would look the same, and no more of it than tells them apart.
fn tell_apart(limits: &mut [LimitNow]) {
    let nameless = |limit: &LimitNow| limit.window.counts == Counts::SomeModel;
    let alike = |a: &LimitNow, b: &LimitNow| {
        (a.window.account == b.window.account && a.window.id != b.window.id)
            && a.window.label == b.window.label
    };
    let all = limits.to_vec();
    for limit in limits.iter_mut().filter(|limit| nameless(limit)) {
        if all.iter().any(|other| alike(limit, other)) {
            let number = limit.reading.scope_of.as_deref().unwrap_or_default();
            let start: String = number.chars().take(4).collect();
            limit.window.label = format!("{} ({start})", limit.window.label);
            limit.reading.label = Some(limit.window.label.clone());
        }
    }
}

/// `weekly`, `30d`, `5h`.
fn every(length_ms: i64) -> String {
    match length_ms / HOUR_MS {
        168 => "weekly".to_owned(),
        24 => "daily".to_owned(),
        hours if hours > 24 && hours % 24 == 0 => format!("{}d", hours / 24),
        hours => format!("{hours}h"),
    }
}

/// It ended longer ago than it is long, so that nobody knows where the one that is open
/// now stands, or whether there is one.
fn is_forgotten(reading: &LimitReading, now: UtcMs) -> bool {
    let until = reading.resets.unwrap_or(reading.at);
    until.0.saturating_add(length(reading)) < now.0
}

/// The login does not have the limit any more, or it counts nothing now: it has ended,
/// and what the same source said after that does not name it. Plans lose windows, and the
/// last reading of one would be told of until it is forgotten.
fn is_gone(reading: &LimitReading, whose: &Whose, owners: &Owners, now: UtcMs) -> bool {
    let length = reading.length_ms;
    let after_length = length.map(|length| UtcMs(reading.at.0.saturating_add(length)));
    let Some(ended) = reading.resets.or(after_length) else {
        return false;
    };
    let since = owners.readings().rev();
    let mut since = since.take_while(|(other, _)| other.at > ended);
    ended <= now && since.any(|(other, its)| other.source == reading.source && its == whose)
}

/// Of one limit, the oldest reading first: the levels to go by.
pub fn levels(history: &[&LimitReading]) -> Vec<Reading> {
    levels_after(&mut Believed::default(), history)
}

/// What [`levels_after`] goes on from: what was believed of a limit's readings so far.
pub type Believed = Belief<Teller>;

/// [`levels`] of the readings that came after those `belief` heard, which it has heard too
/// then: what is believed of each depends on those before it, so one that goes on from where
/// another stopped believes what one of all of them would. A level that was raised is in place
/// of the one before, and where that was believed before these, it is the first, with the date
/// of that one ([`Believed`]).
pub fn levels_after(belief: &mut Believed, history: &[&LimitReading]) -> Vec<Reading> {
    let mut levels = vec![];
    for heard in heard_after(belief, history) {
        heard.onto(&mut levels);
    }
    levels
}

/// What `belief` makes of each of the readings that came after those it heard.
pub fn heard_after(belief: &mut Believed, history: &[&LimitReading]) -> Vec<gate::Believed> {
    let Some(newest) = history.last() else {
        return vec![];
    };
    let told = history.iter().filter_map(|reading| {
        let level = Reading {
            at: reading.at,
            percent: tidy(reading.amount.used_fraction()? * 100.0),
            resets: reading.resets,
        };
        Some(Told {
            who: teller(reading),
            reading: level,
            undated: reading.undated,
            asked: reading.is_asked(),
            by_at_most: reading.by_at_most(),
        })
    });
    if matches!(newest.kind, WindowKind::Continuous | WindowKind::None) {
        return told
            .map(|told| gate::Believed::Level(told.reading))
            .collect();
    }
    let length_ms = length(newest);
    told.filter_map(|told| belief.hear(told, length_ms))
        .collect()
}

fn points(fraction: Option<f64>) -> f64 {
    fraction.unwrap_or(0.0) * 100.0
}

fn standing(
    history: &[&LimitReading],
    whose: &Whose,
    models: &Models,
    now: UtcMs,
) -> Option<LimitNow> {
    let levels = levels(history);
    let said = history.iter().rfind(|reading| reading.refusing.is_some());
    let refusal = said.filter(|said| is_refused(said, now));
    // It only said that it is full.
    let full = |said: &LimitReading| Reading {
        at: said.at,
        percent: 100.0,
        resets: said.resets,
    };
    let mut limit = match (levels.last(), refusal) {
        (Some(level), _) => told(history, *level, &levels, whose, models, now),
        (None, Some(refusal)) => told(history, full(refusal), &[], whose, models, now),
        (None, None) => return None,
    };
    limit.word = said.map(|said| {
        let is_open = |level: &Reading| {
            let ends = level.resets.filter(|resets| *resets > said.at);
            ends.is_some_and(|ends| ends.0.saturating_sub(length(said)) <= said.at.0)
        };
        let alone = |said: &&LimitReading| {
            let limit = told(&[*said], full(said), &[], whose, models, now);
            (limit.reading, limit.window)
        };
        Box::new(Word {
            at: said.at,
            was_open: said.resets.is_some() || levels.iter().any(is_open),
            refusal: refusal.map(alone),
        })
    });
    Some(limit)
}

/// The limit at `level`, the last of `levels`, as `history` tells the rest of it. What requests
/// were told of it is not in it.
fn told(
    history: &[&LimitReading],
    level: Reading,
    levels: &[Reading],
    whose: &Whose,
    models: &Models,
    now: UtcMs,
) -> LimitNow {
    let newest = history[history.len() - 1];
    let length_ms = length(newest);
    let resets = level.resets;
    // A session hears neither, so the last word of who lists all limits stands until the reset.
    let listed = history.iter().rfind(|reading| reading.binding.is_some());
    let listed = listed
        .filter(|reading| resets.is_none_or(|cycle| same_cycle(reading.resets, cycle, length_ms)));
    let burn = burn(levels, now, length_ms);
    let source = history.iter().rfind(|reading| reading.at == level.at);
    let source = *source.unwrap_or(&newest);
    let number = source.scope_of.as_ref().filter(|_| source.scope_is_number);
    let seen = number.and_then(|number| models.get(number));
    let labels = history.iter().rev();
    let label = labels.filter_map(|reading| reading.label.clone()).next();
    let label = label.or_else(|| seen?.last().cloned());
    let mut reading = LimitReading {
        account: whose.account().cloned(),
        at: level.at,
        label,
        amount: Amount {
            fraction: Some(level.percent / 100.0),
            ..source.amount.clone()
        },
        resets,
        binding: listed.and_then(|listed| listed.binding),
        severity: listed.and_then(|listed| listed.severity.clone()),
        ..source.clone()
    };
    let counts = match (&reading.scope, seen) {
        (LimitScope::Model, Some(seen)) => Counts::Models(seen.iter().cloned().collect()),
        (LimitScope::Model, None) if reading.scope_is_number => Counts::SomeModel,
        (LimitScope::Model, None) => Counts::of(&reading.name()),
        _ => Counts::Everything,
    };
    if counts == Counts::SomeModel {
        reading.label = Some(format!("{}, one model", every(length_ms)));
    }
    let window = Window {
        account: name_of(whose),
        id: reading.identity(),
        label: reading.name(),
        counts,
        percent: level.percent,
        low_by: points(newest.low_by),
        refusing: false,
        // Not a moment early: with a part of a second to go it has not reset yet.
        resets_in: resets.map(|resets| -(now.0 - resets.0).div_euclid(1000)),
        length_ms,
        half_hour: burn.half_hour,
        ten_minutes: burn.ten_minutes,
        read_ago: Some((now.0 - level.at.0) / 1000),
        read_every: burn.read_every,
        read_for: burn.read_for,
        live: None,
    };
    let numbers = match &reading.scope_of {
        Some(number) if reading.scope_is_number => [number.clone()].into(),
        Some(name) if reading.scope == LimitScope::Model => {
            let is_its = |seen: &BTreeSet<String>| seen.iter().any(|it| names_match(it, name));
            let its = models.iter().filter(|(_, seen)| is_its(seen));
            its.map(|(number, _)| number.clone()).collect()
        }
        _ => BTreeSet::new(),
    };
    LimitNow {
        reading,
        window,
        numbers,
        word: None,
        refusal_ends: None,
        is_only_refused: false,
    }
}

/// 0.57 is 56.99999999999999 hundredths.
fn tidy(percent: f64) -> f64 {
    (percent * 1e9).round() / 1e9
}

/// Whether requests do not go through, by what `said` said last of that. A statusline has no
/// word on it.
fn is_refused(said: &LimitReading, now: UtcMs) -> bool {
    let stands = match said.resets {
        Some(resets) => resets > now,
        None => said.at.0 + REFUSED_MS > now.0,
    };
    said.refusing == Some(true) && stands
}
