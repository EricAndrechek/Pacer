//! One limit after the other, from the readings of it.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::gate::{Reading, Window, believe, burn, reach_ms};
use pacer_domain::{
    AccountId, LimitId, LimitReading, LimitScope, SessionId, UtcMs, WindowKind, same_cycle,
};
use pacer_ports::StoreResult;

use super::owners::{Limit, Owners, limit, teller};
use super::{Asked, LATELY_MS, name_of};

const HOUR_MS: i64 = 3_600_000;
/// Of a window that does not say how long it is.
const UNKNOWN_LENGTH_MS: i64 = 24 * HOUR_MS;
/// How far before what is needed to begin, so that what a session said first is there to
/// compare with what it says again.
const BEFORE_MS: i64 = HOUR_MS / 2;
/// A refusal with no word on when it ends is tried again after this long: nobody but a
/// request can find out.
const REFUSED_MS: i64 = 15 * 60_000;

#[derive(Default)]
pub struct Found {
    pub windows: Vec<Window>,
    /// The sessions that had an answer lately, by login.
    pub at_work: BTreeMap<String, BTreeSet<SessionId>>,
}

pub fn read(asked: &Asked, owners: &Owners) -> StoreResult<Found> {
    let mut limits: BTreeMap<(Option<AccountId>, Limit), UtcMs> = BTreeMap::new();
    for reading in &owners.newest {
        let Some(account) = owners.of(reading) else {
            continue;
        };
        // A pool is not this login's alone, and no reset gives it back.
        if reading.scope == LimitScope::Pool || is_forgotten(reading, asked.now) {
            continue;
        }
        let newest = limits.entry((account.cloned(), limit(reading)));
        let newest = newest.or_insert(reading.at);
        *newest = reading.at.max(*newest);
    }
    let mut labels = BTreeSet::new(); // of windows that count everything
    for reading in &owners.newest {
        if reading.scope == LimitScope::Account {
            labels.extend(reading.label.clone());
        }
    }

    let mut found = Found::default();
    let mut ranked = vec![];
    for ((account, limit), newest) in limits {
        let history = history(asked, owners, account.as_ref(), &limit, newest)?;
        let account = name_of(account.as_ref());
        for reading in &history {
            if reading.at.0 >= asked.now.0 - LATELY_MS {
                let sessions = found.at_work.entry(account.clone()).or_default();
                sessions.extend(reading.session.clone());
            }
        }
        let rank = limit.1 != LimitScope::Account;
        if let Some(window) = window(&history, account, &labels, asked.now) {
            ranked.push(((window.length_ms, rank, window.label.clone()), window));
        }
    }
    ranked.sort_by(|(a, _), (b, _)| a.cmp(b));
    found.windows = ranked.into_iter().map(|(_, window)| window).collect();
    Ok(found)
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

/// What was read of one limit, as far back as anything asks for, oldest first.
fn history(
    asked: &Asked,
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
    let since = UtcMs((asked.now.0 - reach).min(newest.0) - BEFORE_MS);
    let of = |account: Option<&AccountId>| LimitId {
        provider: asked.agent.clone(),
        account: account.cloned(),
        window: window.clone(),
        scope: scope.clone(),
        scope_of: scope_of.clone(),
    };
    let mut history = vec![];
    if account.is_some() {
        history = asked.views.limit_history(&of(account), since)?.value;
    }
    let unnamed = owners.newest.iter().filter(is_it);
    let mut unnamed = unnamed.filter(|reading| reading.account.is_none());
    if unnamed.any(|reading| owners.of(reading) == Some(account)) {
        let all = asked.views.limit_history(&of(None), since)?.value;
        let own = all.into_iter();
        history.extend(own.filter(|reading| owners.of(reading) == Some(account)));
    }
    history.retain(|reading| reading.at <= asked.now);
    // Statuslines tell whole seconds. Of two at once the higher one is the later.
    let level = |reading: &LimitReading| reading.amount.used_fraction().unwrap_or(0.0);
    history.sort_by(|a, b| {
        let order = (a.at, a.resets).cmp(&(b.at, b.resets));
        order.then_with(|| level(a).total_cmp(&level(b)))
    });
    Ok(history)
}

fn window(
    history: &[LimitReading],
    account: String,
    labels: &BTreeSet<String>,
    now: UtcMs,
) -> Option<Window> {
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
    let (id, label, model) = names(history, newest, labels);
    Some(Window {
        account,
        id,
        label,
        model,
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
    })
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

/// Its id, what people are told, and the model it counts. A model's own limit has only a
/// number until a request of that model was seen to count towards it.
fn names(
    history: &[LimitReading],
    newest: &LimitReading,
    labels: &BTreeSet<String>,
) -> (String, String, String) {
    let window = newest.window.as_str();
    let label = history.iter().rev().find_map(|one| one.label.as_deref());
    let of = newest.scope_of.as_deref().unwrap_or_default();
    let is_digit = |c: char| c.is_ascii_digit();
    match newest.scope {
        LimitScope::Account => {
            let label = label.unwrap_or(window);
            (window.to_owned(), label.to_owned(), String::new())
        }
        LimitScope::Model => {
            let model = match label {
                // Called `7d` like the one for everything, with its model beside it.
                Some(label) if labels.contains(label) || label.starts_with(is_digit) => {
                    of.to_owned()
                }
                Some(label) => label.to_owned(),
                None => format!("scope {of}"),
            };
            let of = if model == of { "" } else { of };
            (format!("{window}|{model}|{of}"), model.clone(), model)
        }
        _ => {
            let group = if of.is_empty() { window } else { of };
            (
                format!("{window}||{group}"),
                group.to_owned(),
                String::new(),
            )
        }
    }
}
