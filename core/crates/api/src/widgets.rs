//! The file that the widgets of the Mac app are drawn from: `core/docs/widget-file.md`.
//!
//! A widget is drawn by a program that the system starts for a moment, long after this was
//! written as often as not. So there are only days and moments in it, and no "today" and no
//! "in two hours": what those are is for whoever draws.

use std::collections::BTreeMap;

use pacer_domain::{Day, UtcMs};
use serde::Serialize;

use crate::Moment;
use crate::accounts::day;

/// Bumped by a change that would break a reader. A new field is none.
pub const WIDGETS_VERSION: u32 = 1;

/// How a window filled is told in so many points: a widget is a few hundred dots wide.
pub const WIDGET_POINTS: i64 = 120;

const MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Widgets {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_account_id: Option<String>,
    /// As `/v1/accounts` has them, so that they add up to everything.
    pub accounts: Vec<WidgetAccount>,
    /// Every one that is in a day here, by name.
    pub projects: Vec<WidgetProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAccount {
    pub id: String,
    pub label: String,
    /// Those with a field of their own in `/v1/snapshot` first, then by identity.
    pub windows: Vec<WidgetWindow>,
    /// The one that was used last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<WidgetSession>,
    /// The oldest first, and none on which nothing was used.
    pub days: Vec<WidgetDay>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetWindow {
    pub identity: String,
    pub label: String,
    pub group: String,
    /// One of those in `scoped` of `/v1/snapshot`: of one model, or of another part of all
    /// that an account is used for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scoped: bool,
    /// As in `/v1/snapshot`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    pub length_seconds: i64,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    pub sampled_at: Moment,
    /// How it filled since it began, the oldest first.
    pub points: Vec<WidgetPoint>,
    /// As in `/v1/limits`: the number to show between readings, whether it is an estimate, and
    /// when it stops with nothing new, so that a widget can be drawn again then. All three or
    /// none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_percentage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_is_estimate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_until: Option<Moment>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPoint {
    pub at: Moment,
    pub used_percent: f64,
    /// Nobody read it for a while before this, so no line leads here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub after_gap: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    pub total_tokens: u64,
    pub first_active_at: Moment,
    pub last_active_at: Moment,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetDay {
    #[serde(serialize_with = "day")]
    pub date: Day,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// Of every kind, also what was read from a cache.
    pub total_tokens: u64,
    /// What each cost, in dollars.
    pub models: BTreeMap<String, f64>,
    /// And each project, by its id here.
    pub projects: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WidgetProject {
    pub id: String,
    pub name: String,
}

impl Widgets {
    /// Whether a widget that is drawn from this looks other than one drawn from `written`, now
    /// or before `soon_ms` are over. The system draws a widget some dozens of times a day and no
    /// more, so the file is written again for nothing that none of them shows: a part of a
    /// percent or of a cent, the fourth digit of a count, the seconds of a moment, a reading that
    /// says the same again. What it compares is in [`Widgets::shown`], and beside that when an
    /// estimate stops: a later end is news once the one that is written is about to pass, and an
    /// earlier one at once.
    pub fn shows_other_than(&self, written: &Self, now: UtcMs, soon_ms: i64) -> bool {
        if self.shown() != written.shown() {
            return true;
        }
        // Alike as shown, so the same windows in the same order.
        let ends = |all: &Self| -> Vec<Option<Moment>> {
            let windows = all.accounts.iter().flat_map(|account| &account.windows);
            windows.map(|window| window.live_until).collect()
        };
        let (new, old) = (ends(self), ends(written));
        new.into_iter().zip(old).any(|ends| match ends {
            (Some(Moment(UtcMs(new))), Some(Moment(UtcMs(old)))) => {
                new + MINUTE_MS < old || (old <= now.0 + soon_ms && new > old + MINUTE_MS)
            }
            _ => false,
        })
    }

    /// This as the widgets show it: levels in whole percent, money in cents, counts in three
    /// digits, moments by the minute, and each point of a window at the place of its 120th. When
    /// a limit was read is shown by none, and when an estimate stops is not a number on a
    /// screen: neither is told apart here.
    #[must_use]
    pub fn shown(&self) -> Self {
        let mut shown = self.clone();
        for account in &mut shown.accounts {
            account.windows.iter_mut().for_each(WidgetWindow::show);
            if let Some(session) = &mut account.session {
                session.cost_usd = cents(session.cost_usd);
                session.total_tokens = three_digits(session.total_tokens);
                session.first_active_at = minute_of(session.first_active_at);
                session.last_active_at = minute_of(session.last_active_at);
            }
            for day in &mut account.days {
                day.cost_usd = cents(day.cost_usd);
                day.total_tokens = three_digits(day.total_tokens);
                let costs = day.models.values_mut().chain(day.projects.values_mut());
                costs.for_each(|cost| *cost = cents(*cost));
            }
        }
        shown
    }
}

impl WidgetWindow {
    fn show(&mut self) {
        let nowhen = Moment(UtcMs(0));
        self.used_percent = self.used_percent.round();
        self.live_percentage = self.live_percentage.map(f64::round);
        // The provider says the same reset anew each time, some milliseconds off.
        self.resets_at = self
            .resets_at
            .map(|at| minute_of(Moment(UtcMs(at.0.0 + MINUTE_MS / 2))));
        self.sampled_at = nowhen;
        self.live_until = self.live_until.map(|_| nowhen);
        // Its 120ths begin where it does (its reset as shown, less its length), and not where the
        // clock's do: the 120ths of a week that began at 18:20 are 84 minutes apart from 18:20.
        // Told apart by the clock's, two readings of one 120th were other whenever one of the
        // clock's began between them, and the file was written for nothing a widget shows.
        let length = self.length_seconds * 1000;
        let each = (length / WIDGET_POINTS).max(1);
        let start = self.resets_at.map_or(0, |at| at.0.0 - length);
        for point in &mut self.points {
            let place = (point.at.0.0 - start).div_euclid(each);
            point.at = Moment(UtcMs(start + place * each));
            point.used_percent = point.used_percent.round();
        }
    }
}

fn cents(dollars: f64) -> f64 {
    (dollars * 100.0).round() / 100.0
}

fn minute_of(moment: Moment) -> Moment {
    Moment(UtcMs(moment.0.0.div_euclid(MINUTE_MS) * MINUTE_MS))
}

/// As counts are said: 15,310,022 is "15.3M". None is said in more digits than three.
fn three_digits(count: u64) -> u64 {
    let Some(more) = count
        .checked_ilog10()
        .and_then(|digits| digits.checked_sub(2))
    else {
        return count;
    };
    let unit = 10_u64.pow(more);
    count.saturating_add(unit / 2) / unit * unit
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR_MS: i64 = 60 * MINUTE_MS;
    /// 2026-12-18T15:00:00Z.
    const NOW: i64 = 1_797_606_000_000;

    fn widgets() -> Widgets {
        let window = WidgetWindow {
            identity: "session".to_owned(),
            label: "Session".to_owned(),
            group: "session".to_owned(),
            scoped: false,
            is_active: Some(true),
            length_seconds: 5 * 3600,
            used_percent: 37.2,
            resets_at: Some(Moment(UtcMs(NOW + 2 * HOUR_MS))),
            sampled_at: Moment(UtcMs(NOW - 40_000)),
            points: vec![WidgetPoint {
                at: Moment(UtcMs(NOW - 40_000)),
                used_percent: 37.2,
                after_gap: false,
            }],
            live_percentage: Some(38.1),
            live_is_estimate: Some(true),
            live_until: Some(Moment(UtcMs(NOW + 50 * MINUTE_MS))),
        };
        let day = WidgetDay {
            date: Day(20_805),
            cost_usd: 12.502,
            total_tokens: 15_310_022,
            models: BTreeMap::from([("claude-opus-5".to_owned(), 12.502)]),
            projects: BTreeMap::from([("4171f739e27c".to_owned(), 12.502)]),
        };
        let session = WidgetSession {
            project: Some("site".to_owned()),
            model: Some("claude-opus-5".to_owned()),
            cost_usd: 4.201_883,
            total_tokens: 5_120_334,
            first_active_at: Moment(UtcMs(NOW - 3 * HOUR_MS + 5_000)),
            last_active_at: Moment(UtcMs(NOW - 55_000)),
        };
        Widgets {
            version: WIDGETS_VERSION,
            active_account_id: Some("a".to_owned()),
            accounts: vec![WidgetAccount {
                id: "a".to_owned(),
                label: "Acme".to_owned(),
                windows: vec![window],
                session: Some(session),
                days: vec![day],
            }],
            projects: vec![],
        }
    }

    /// `written` with something else in it.
    fn with(change: impl FnOnce(&mut WidgetAccount)) -> Widgets {
        let mut other = widgets();
        change(&mut other.accounts[0]);
        other
    }

    fn is_other(change: impl FnOnce(&mut WidgetAccount)) -> bool {
        with(change).shows_other_than(&widgets(), UtcMs(NOW), 2 * MINUTE_MS)
    }

    #[test]
    fn what_no_widget_shows_is_not_other() {
        assert!(!is_other(|_| {}));
        // A reading that says the same, a few seconds later, and the reset as it says it now.
        assert!(!is_other(|it| {
            let window = &mut it.windows[0];
            window.sampled_at = Moment(UtcMs(NOW - 2_000));
            window.used_percent = 37.4;
            window.live_percentage = Some(38.4);
            window.resets_at = Some(Moment(UtcMs(NOW + 2 * HOUR_MS - 310)));
            window.points[0].at = Moment(UtcMs(NOW - 2_000));
            window.points[0].used_percent = 37.4;
            // And the estimate stands for as much longer, which is far off.
            window.live_until = Some(Moment(UtcMs(NOW + 50 * MINUTE_MS + 38_000)));
        }));
        // A request for a part of a cent.
        assert!(!is_other(|it| {
            it.days[0].cost_usd = 12.504;
            it.days[0].total_tokens = 15_330_022;
            *it.days[0].models.get_mut("claude-opus-5").unwrap() = 12.504;
            *it.days[0].projects.get_mut("4171f739e27c").unwrap() = 12.504;
            let session = it.session.as_mut().unwrap();
            session.cost_usd = 4.203_9;
            session.total_tokens = 5_122_334;
            session.last_active_at = Moment(UtcMs(NOW - 3_000));
        }));
    }

    #[test]
    fn what_a_widget_shows_is_other() {
        assert!(is_other(|it| it.windows[0].used_percent = 37.6));
        assert!(is_other(|it| it.windows[0].live_percentage = Some(38.6)));
        assert!(is_other(|it| it.windows[0].live_percentage = None));
        assert!(is_other(|it| it.windows[0].live_is_estimate = Some(false)));
        assert!(is_other(|it| it.windows[0].is_active = None));
        assert!(is_other(|it| it.windows[0].points[0].used_percent = 38.0));
        assert!(is_other(|it| {
            // The next 120th of the window.
            it.windows[0].points[0].at = Moment(UtcMs(NOW + 150_000));
        }));
        assert!(is_other(|it| {
            it.windows[0].resets_at = Some(Moment(UtcMs(NOW + 7 * HOUR_MS)));
        }));
        assert!(is_other(|it| it.days[0].cost_usd = 12.51));
        assert!(is_other(|it| it.days[0].total_tokens = 15_360_022));
        assert!(is_other(|it| {
            *it.days[0].projects.get_mut("4171f739e27c").unwrap() = 12.51;
        }));
        assert!(is_other(|it| it.session.as_mut().unwrap().cost_usd = 4.21));
        assert!(is_other(|it| {
            it.session.as_mut().unwrap().last_active_at = Moment(UtcMs(NOW + 5_000));
        }));
        assert!(is_other(|it| it.label = "Globex".to_owned()));
    }

    /// A week that began at 18:20 has its 120ths 84 minutes apart from then, and the clock's
    /// fall elsewhere: one of them begins at 15:12.
    #[test]
    fn a_point_is_told_apart_by_the_120th_of_its_own_window() {
        let week = |at: i64| {
            with(|it| {
                let window = &mut it.windows[0];
                window.length_seconds = 7 * 24 * 3600;
                window.resets_at = Some(Moment(UtcMs(NOW + 3 * HOUR_MS + 20 * MINUTE_MS)));
                window.points[0].at = Moment(UtcMs(at));
            })
        };
        let other = |at: i64, written: i64| {
            week(at).shows_other_than(&week(written), UtcMs(NOW), 2 * MINUTE_MS)
        };
        // 14:08 to 15:32 is one of its 120ths.
        let clocks = NOW + 12 * MINUTE_MS;
        assert!(!other(clocks + 10_000, clocks - 10_000));
        let next = NOW + 32 * MINUTE_MS;
        assert!(!other(next - 1, NOW - 52 * MINUTE_MS));
        assert!(other(next, next - 1));
    }

    #[test]
    fn an_estimate_that_stands_for_longer_is_other_when_the_written_end_is_near() {
        let later = |it: &mut WidgetAccount| {
            it.windows[0].live_until = Some(Moment(UtcMs(NOW + 55 * MINUTE_MS)));
        };
        let new = with(later);
        assert!(!new.shows_other_than(&widgets(), UtcMs(NOW), 2 * MINUTE_MS));
        let near = UtcMs(NOW + 48 * MINUTE_MS + 1);
        assert!(new.shows_other_than(&widgets(), near, 2 * MINUTE_MS));
        // One that stops sooner than is written is other at once: a widget would go on with it.
        assert!(is_other(|it| {
            it.windows[0].live_until = Some(Moment(UtcMs(NOW + 20 * MINUTE_MS)));
        }));
        // But not for the reset saying itself some milliseconds sooner.
        assert!(!is_other(|it| {
            it.windows[0].live_until = Some(Moment(UtcMs(NOW + 50 * MINUTE_MS - 400)));
        }));
    }

    #[test]
    fn counts_are_told_apart_by_three_digits() {
        assert_eq!(three_digits(0), 0);
        assert_eq!(three_digits(999), 999);
        assert_eq!(three_digits(1_234), 1_230);
        assert_eq!(three_digits(1_235), 1_240);
        assert_eq!(three_digits(15_310_022), 15_300_000);
        assert_eq!(three_digits(u64::MAX), 18_400_000_000_000_000_000);
    }
}
