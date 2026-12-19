//! The logins that are not judged, as `report`, `json` and a pause tell of them (O1 to
//! O3).

use pacer_domain::gate::{Heartbeat, Level, Login, State};

use super::sight::Sight;
use super::words::{Clock, number, percent, used_before};

pub struct Others<'a> {
    logins: &'a [Login],
    /// A running switcher only moves to its own targets, so "with room" counts those.
    heartbeat: Option<&'a Heartbeat>,
}

impl<'a> Others<'a> {
    /// `None` when there are none, or all logins are judged.
    pub fn of(sight: &'a Sight) -> Option<Self> {
        let logins = sight.others.as_deref()?;
        (!logins.is_empty()).then_some(Self {
            logins,
            heartbeat: sight.heartbeat.as_ref(),
        })
    }

    fn are(&self, state: State) -> impl Iterator<Item = &'a Login> {
        let logins = self.logins.iter();
        logins.filter(move |login| login.state == state)
    }

    fn in_rotation(&self, login: &Login) -> bool {
        self.heartbeat
            .is_none_or(|heartbeat| heartbeat.uses(&login.account))
    }

    /// When the first of those that are spent is free again.
    fn spent_until(&self) -> Option<i64> {
        self.are(State::Spent)
            .filter_map(|login| login.free_in)
            .min()
    }

    /// `other logins: 1 with room (5h 12%, 7d 30%), 1 full until Sat`
    pub fn line(&self, clock: Clock) -> String {
        let (moving, outside): (Vec<_>, Vec<_>) = self
            .are(State::Room)
            .partition(|login| self.in_rotation(login));
        let mut parts = vec![];
        for (logins, what) in [
            (moving, "with room"),
            (outside, "with room outside the rotation"),
        ] {
            let emptiest = logins.iter().min_by(|a, b| a.peak().total_cmp(&b.peak()));
            if let Some(emptiest) = emptiest {
                let levels = levels(&emptiest.windows);
                parts.push(format!("{} {what} ({levels})", logins.len()));
            }
        }
        match self.are(State::Near).count() {
            0 => {}
            1 => parts.push("1 near its limit".to_owned()),
            several => parts.push(format!("{several} near their limit")),
        }
        let spent = self.are(State::Spent).count();
        if spent > 0 {
            let until = self.spent_until();
            let until = until.map(|seconds| format!(" until {}", clock.until(seconds)));
            parts.push(format!("{spent} full{}", until.unwrap_or_default()));
        }
        format!("other logins: {}", parts.join(", "))
    }

    pub fn json(&self) -> String {
        let count = |state| self.are(state).count();
        let outside = self.are(State::Room);
        let outside = outside.filter(|login| !self.in_rotation(login)).count();
        let running = self.heartbeat.is_some();
        let logins = self.logins.iter().map(|login| {
            let state = match login.state {
                State::Room => "room",
                State::Near => "near",
                State::Spent => "spent",
            };
            let mine = if running {
                format!("\"inRotation\": {}, ", self.in_rotation(login))
            } else {
                String::new()
            };
            format!(
                "{{\"account\": \"{}\", \"state\": \"{state}\", \"freeInSeconds\": {}, \
                 {mine}\"windows\": [{}]}}",
                login.account,
                or_null(login.free_in),
                windows(&login.windows)
            )
        });
        let logins: Vec<_> = logins.collect();
        let outside = if running {
            format!("\"withRoomOutsideRotation\": {outside}, ")
        } else {
            String::new()
        };
        format!(
            "{{\"withRoom\": {}, {outside}\"nearLimit\": {}, \"spent\": {}, \
             \"spentUntilSeconds\": {}, \"logins\": [{}]}}",
            count(State::Room),
            count(State::Near),
            count(State::Spent),
            or_null(self.spent_until()),
            logins.join(", ")
        )
    }
}

fn levels(windows: &[Level]) -> String {
    let used = |window: &Level| match window.resets_in {
        // The recorded cases have the number in the first minute, as the gate has.
        Some(..=-60) => used_before(window.percent, window.resets_in),
        _ => format!("{}%", percent(window.percent)),
    };
    let level = |window: &Level| format!("{} {}", window.label, used(window));
    let levels: Vec<_> = windows.iter().map(level).collect();
    levels.join(", ")
}

fn windows(windows: &[Level]) -> String {
    let one = |window: &Level| {
        format!(
            "{{\"label\": \"{}\", \"usedPercent\": {}, \"resetsInSeconds\": {}}}",
            window.label,
            number(window.percent),
            or_null(window.resets_in.map(|seconds| seconds.max(0)))
        )
    };
    let all: Vec<_> = windows.iter().map(one).collect();
    all.join(", ")
}

pub fn or_null(value: Option<i64>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}
