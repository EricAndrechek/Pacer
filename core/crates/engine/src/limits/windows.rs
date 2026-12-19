//! One limit after the other, from the readings of it.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::gate::{Reading, Window, believe, burn, names_match, reach_ms};
use pacer_domain::{
    AccountId, Amount, LimitId, LimitReading, LimitScope, ProviderId, SessionId, UtcMs, WindowKind,
    same_cycle,
};
use pacer_ports::{StoreResult, Views};

use super::owners::{Limit, Owners, SAME_MOMENT_MS, limit, teller};
use super::{LATELY_MS, name_of};

const HOUR_MS: i64 = 3_600_000;
/// Of a window that does not say how long it is.
const UNKNOWN_LENGTH_MS: i64 = 24 * HOUR_MS;
/// How far before what is needed to begin, so that what a session said first is there to
/// compare with what it says again.
const BEFORE_MS: i64 = HOUR_MS / 2;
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
    let mut limits: BTreeMap<(Option<AccountId>, Limit), UtcMs> = BTreeMap::new();
    for reading in &owners.newest {
        let Some(account) = owners.of(reading) else {
            continue;
        };
        // A pool is not this login's alone, and no reset gives it back.
        let is_its = reading.scope != LimitScope::Pool;
        if !is_its || is_forgotten(reading, now) || is_gone(reading, account, owners, now) {
            continue;
        }
        let newest = limits.entry((account.cloned(), limit(reading)));
        let newest = newest.or_insert(reading.at);
        *newest = reading.at.max(*newest);
    }

    let mut found = Found::default();
    let mut ranked = vec![];
    for ((account, limit), newest) in limits {
        let history = history(views, agent, now, owners, account.as_ref(), &limit, newest)?;
        let name = name_of(account.as_ref());
        for reading in &history {
            if reading.at.0 >= now.0 - LATELY_MS {
                let sessions = found.at_work.entry(name.clone()).or_default();
                sessions.extend(reading.session.clone());
            }
        }
        let rank = limit.1 != LimitScope::Account;
        if let Some(limit) = standing(&history, account, now) {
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
    Ok(found)
}

/// Whether two are one limit of one model, which one source names and another only
/// numbers: they end together, and the one who numbers it has seen which model it is.
fn is_one(a: &LimitNow, b: &LimitNow) -> bool {
    let (one, two) = (&a.reading, &b.reading);
    let both = (one.scope == LimitScope::Model && two.scope == LimitScope::Model)
        && (&one.account, &one.window) == (&two.account, &two.window);
    let ends = one.resets.zip(two.resets);
    let together = ends.is_some_and(|(a, b)| a.0.abs_diff(b.0) < SAME_MOMENT_MS);
    let is_other = is_numbered(a) != is_numbered(b);
    both && together && is_other && names_match(&a.window.model, &b.window.model)
}

fn is_numbered(limit: &LimitNow) -> bool {
    let of = limit.reading.scope_of.as_deref().unwrap_or_default();
    of.bytes().all(|byte| byte.is_ascii_digit())
}

/// The name that stays, with what was said last.
fn together(a: LimitNow, b: LimitNow) -> LimitNow {
    let (named, other) = if is_numbered(&a) { (b, a) } else { (a, b) };
    if named.reading.at >= other.reading.at {
        return named;
    }
    LimitNow {
        reading: LimitReading {
            scope_of: named.reading.scope_of,
            label: named.reading.label,
            ..other.reading
        },
        window: Window {
            id: named.window.id,
            label: named.window.label,
            model: named.window.model,
            ..other.window
        },
    }
}

fn length(reading: &LimitReading) -> i64 {
    reading.length_ms.unwrap_or(UNKNOWN_LENGTH_MS)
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
fn is_gone(
    reading: &LimitReading,
    account: Option<&AccountId>,
    owners: &Owners,
    now: UtcMs,
) -> bool {
    let length = reading.length_ms;
    let after_length = length.map(|length| UtcMs(reading.at.0.saturating_add(length)));
    let Some(ended) = reading.resets.or(after_length) else {
        return false;
    };
    let said_since = |other: &&LimitReading| {
        other.at > ended && other.source == reading.source && owners.of(other) == Some(account)
    };
    ended <= now && owners.newest.iter().any(|other| said_since(&other))
}

/// What was read of one limit, as far back as anything asks for, oldest first.
fn history(
    views: &dyn Views,
    agent: &ProviderId,
    now: UtcMs,
    owners: &Owners,
    account: Option<&AccountId>,
    (window, scope, scope_of): &Limit,
    newest: UtcMs,
) -> StoreResult<Vec<LimitReading>> {
    let is_it = |reading: &&LimitReading| {
        limit(reading) == (window.clone(), scope.clone(), scope_of.clone())
    };
    let longest = owners.newest.iter().filter(is_it).map(length).max();
    let reach = reach_ms(longest.unwrap_or(UNKNOWN_LENGTH_MS));
    let since = UtcMs((now.0 - reach).min(newest.0) - BEFORE_MS);
    let of = |account: Option<&AccountId>| LimitId {
        provider: agent.clone(),
        account: account.cloned(),
        window: window.clone(),
        scope: scope.clone(),
        scope_of: scope_of.clone(),
    };
    let mut history = vec![];
    if account.is_some() {
        history = views.limit_history(&of(account), since)?.value;
    }
    let unnamed = owners.newest.iter().filter(is_it);
    let mut unnamed = unnamed.filter(|reading| reading.account.is_none());
    if unnamed.any(|reading| owners.of(reading) == Some(account)) {
        let all = views.limit_history(&of(None), since)?.value;
        let own = all.into_iter();
        history.extend(own.filter(|reading| owners.of(reading) == Some(account)));
    }
    let waiting = owners.waiting.iter().filter(is_it);
    let waiting = waiting.filter(|reading| owners.of(reading) == Some(account));
    history.extend(waiting.cloned());
    history.retain(|reading| reading.at <= now);
    // Statuslines tell whole seconds. Of two at once the higher one is the later.
    let level = |reading: &LimitReading| reading.amount.used_fraction().unwrap_or(0.0);
    history.sort_by(|a, b| {
        let order = (a.at, a.resets).cmp(&(b.at, b.resets));
        order.then_with(|| level(a).total_cmp(&level(b)))
    });
    history.dedup(); // what was waiting may have been stored meanwhile
    Ok(history)
}

fn standing(history: &[LimitReading], account: Option<AccountId>, now: UtcMs) -> Option<LimitNow> {
    let newest = history.last()?;
    let length_ms = length(newest);
    let points = |fraction: Option<f64>| fraction.unwrap_or(0.0) * 100.0;
    let low_by = points(newest.low_by);
    let levels = history.iter().filter_map(|reading| {
        let level = Reading {
            at: reading.at,
            percent: tidy(reading.amount.used_fraction()? * 100.0),
            resets: reading.resets,
        };
        Some((teller(reading), level))
    });
    let levels = if matches!(newest.kind, WindowKind::Continuous | WindowKind::None) {
        levels.map(|(_, level)| level).collect()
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
    let source = source.unwrap_or(newest);
    let mut labels = history.iter().rev();
    let reading = LimitReading {
        account,
        at: level.at,
        label: labels.find_map(|reading| reading.label.clone()),
        amount: Amount {
            fraction: Some(level.percent / 100.0),
            ..source.amount.clone()
        },
        resets,
        ..source.clone()
    };
    let label = reading.name();
    let window = Window {
        account: name_of(reading.account.as_ref()),
        id: reading.identity(),
        model: match reading.scope {
            LimitScope::Model => label.clone(),
            _ => String::new(),
        },
        label,
        percent: level.percent,
        low_by,
        refusing: refusing.is_some(),
        resets_in: resets.map(|resets| (resets.0 - now.0).div_euclid(1000)),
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
fn refusal(history: &[LimitReading], now: UtcMs) -> Option<&LimitReading> {
    let last = history.iter().rfind(|reading| reading.refusing.is_some())?;
    let stands = match last.resets {
        Some(resets) => resets > now,
        None => last.at.0 + REFUSED_MS > now.0,
    };
    (last.refusing == Some(true) && stands).then_some(last)
}
