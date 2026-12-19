//! One limit after the other, from the readings of it.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::gate::{Counts, Reading, Told, Window, believe, burn, names_match};
use pacer_domain::{
    Amount, LimitReading, LimitScope, ProviderId, SessionId, SourceId, UtcMs, WindowKind,
    same_cycle,
};
use pacer_ports::{StoreResult, Views};

use super::logins::{Limit, Whose, is_same_moment, length, limit, teller};
use super::owners::Owners;
use super::{LATELY_MS, name_of};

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
}

#[derive(Default)]
pub struct Found {
    pub limits: Vec<LimitNow>,
    /// The sessions that had an answer lately, by login.
    pub at_work: BTreeMap<String, BTreeSet<SessionId>>,
}

pub fn read(
    views: &dyn Views,
    agent: &ProviderId,
    now: UtcMs,
    owners: &Owners,
) -> StoreResult<Found> {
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
    let mut found = Found::default();
    let mut ranked = vec![];
    for (whose, limit) in limits {
        let history = owners.history(whose, &limit, now);
        let name = name_of(whose);
        for reading in &history {
            if reading.at.0 >= now.0 - LATELY_MS {
                let sessions = found.at_work.entry(name.clone()).or_default();
                sessions.extend(reading.session.clone());
            }
        }
        let rank = limit.1 != LimitScope::Account;
        if let Some(limit) = standing(&history, whose, &models, now) {
            let window = &limit.window;
            ranked.push(((window.length_ms, rank, window.label.clone()), limit));
        }
    }
    ranked.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (_, limit) in ranked {
        match found.limits.iter_mut().find(|known| is_one(known, &limit)) {
            Some(known) => *known = together(known.clone(), limit),
            None => found.limits.push(limit),
        }
    }
    tell_apart(&mut found.limits);
    Ok(found)
}

/// The models that each number was ever seen with. An answer names the one it was for and
/// only numbers the others, which one belongs to for good.
fn models(
    views: &dyn Views,
    agent: &ProviderId,
    owners: &Owners,
) -> StoreResult<BTreeMap<String, BTreeSet<String>>> {
    let told = owners.readings();
    let told = told.filter_map(|(reading, _)| reading.model_of_number());
    let mut models: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for known in views.limit_models()?.value.into_iter().chain(told) {
        if known.provider == *agent {
            models.entry(known.number).or_default().insert(known.model);
        }
    }
    Ok(models)
}

/// Whether two are one limit of one model, which one source names and another only
/// numbers: they end together, and somebody has seen which model the number is of.
fn is_one(a: &LimitNow, b: &LimitNow) -> bool {
    let (one, two) = (&a.reading, &b.reading);
    let both = (one.scope == LimitScope::Model && two.scope == LimitScope::Model)
        && (&a.window.account, &one.window) == (&b.window.account, &two.window);
    let ends = one.resets.zip(two.resets);
    let together = ends.is_some_and(|(a, b)| is_same_moment(a, b));
    let is_other = one.scope_is_number != two.scope_is_number;
    let names = |limit: &LimitNow| match &limit.window.counts {
        Counts::Models(names) => names.clone(),
        Counts::Everything | Counts::SomeModel => vec![],
    };
    let mut pairs = names(a).into_iter().flat_map(|a| {
        let b = names(b).into_iter();
        b.map(move |b| (a.clone(), b))
    });
    both && together && is_other && pairs.any(|(a, b)| names_match(&a, &b))
}

/// The name that stays, with what was said last.
fn together(a: LimitNow, b: LimitNow) -> LimitNow {
    let (named, other) = if a.reading.scope_is_number {
        (b, a)
    } else {
        (a, b)
    };
    if named.reading.at >= other.reading.at {
        return named;
    }
    LimitNow {
        reading: LimitReading {
            scope_of: named.reading.scope_of,
            scope_is_number: named.reading.scope_is_number,
            label: named.reading.label,
            ..other.reading
        },
        window: Window {
            id: named.window.id,
            label: named.window.label,
            counts: named.window.counts,
            ..other.window
        },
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

fn standing(
    history: &[&LimitReading],
    whose: &Whose,
    models: &BTreeMap<String, BTreeSet<String>>,
    now: UtcMs,
) -> Option<LimitNow> {
    let newest = *history.last()?;
    let length_ms = length(newest);
    let points = |fraction: Option<f64>| fraction.unwrap_or(0.0) * 100.0;
    let low_by = points(newest.low_by);
    let levels = history.iter().filter_map(|reading| {
        let level = Reading {
            at: reading.at,
            percent: tidy(reading.amount.used_fraction()? * 100.0),
            resets: reading.resets,
        };
        Some(Told {
            who: teller(reading),
            reading: level,
            undated: reading.undated,
        })
    });
    let levels = if matches!(newest.kind, WindowKind::Continuous | WindowKind::None) {
        levels.map(|told| told.reading).collect()
    } else {
        believe(levels, length_ms, points(newest.step) + low_by)
    };
    let refusal = refusal(history, now);
    let level = match (levels.last(), refusal) {
        (Some(level), _) => *level,
        // It only said that it is full.
        (None, Some(refusal)) => Reading {
            at: refusal.at,
            percent: 100.0,
            resets: refusal.resets,
        },
        (None, None) => return None,
    };
    let refusing = refusal.filter(|refusal| {
        let cycle = level.resets.or(refusal.resets);
        cycle.is_none_or(|cycle| same_cycle(refusal.resets, cycle, length_ms))
    });
    let resets = level.resets.or(refusing.and_then(|refusal| refusal.resets));
    let burn = burn(&levels, now, length_ms);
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
        low_by,
        refusing: refusing.is_some(),
        // Not a moment early: with a part of a second to go it has not reset yet.
        resets_in: resets.map(|resets| -(now.0 - resets.0).div_euclid(1000)),
        length_ms,
        half_hour: burn.half_hour,
        ten_minutes: burn.ten_minutes,
        read_ago: Some((now.0 - level.at.0) / 1000),
        read_every: burn.read_every,
        read_for: burn.read_for,
    };
    Some(LimitNow { reading, window })
}

/// 0.57 is 56.99999999999999 hundredths.
fn tidy(percent: f64) -> f64 {
    (percent * 1e9).round() / 1e9
}

/// The last word on whether requests go through, if it is that they do not and still
/// stands. A statusline has no word on it.
fn refusal<'a>(history: &[&'a LimitReading], now: UtcMs) -> Option<&'a LimitReading> {
    let last = *history.iter().rfind(|reading| reading.refusing.is_some())?;
    let stands = match last.resets {
        Some(resets) => resets > now,
        None => last.at.0 + REFUSED_MS > now.0,
    };
    (last.refusing == Some(true) && stands).then_some(last)
}
