//! What a wait says before it ends.

use pacer_domain::gate::{Headroom, Say};

use crate::gate::say::Told;
use crate::gate::words::{human, number, percent, short, shorts};

impl Told<'_> {
    /// For an agent that sees no numbers.
    pub(super) fn on_the_way(&self, say: &Say) -> Option<String> {
        Some(match say {
            Say::LoginMoved { .. } => "the login switched — waiting for Pacer's data to follow it \
                 before judging the new login…"
                .to_owned(),
            Say::SwitchedFull { .. } => {
                "switched login, but the new one is at its limit too — still waiting.".to_owned()
            }
            Say::SwitchedShort { stop, .. } => format!(
                "switched login, but the new one is short of room — still waiting, for more room \
                 or its reset ({}).",
                self.clock.after(stop.resets_in)
            ),
            Say::Waiting { left, room, .. } => {
                let clock = self.clock.after(*left);
                let room = room.map(|at| self.room(at));
                let room = room.unwrap_or("a switch to a login with room".to_owned());
                format!("paused — waiting for room: {room}, or the reset ({clock})…")
            }
            Say::WaitingForSwitch { .. } => "paused — waiting for the account switcher to move to \
                 a login with room…"
                .to_owned(),
            Say::WaitingForRoom { left, at, .. } => format!(
                "paused — {}, before this login's reset ({}); waiting for the switch…",
                self.room(*at),
                self.clock.after(*left)
            ),
            Say::WaitingForAnswer { within, .. } => format!(
                "paused — waiting up to {} for the account switcher to answer this limit…",
                human(*within)
            ),
            Say::WaitingForSooner { left, sooner, .. } => format!(
                "paused — the limit resets {}, beyond --max-wait; another window at its limit \
                 resets {}. Holding until then…",
                self.clock.after(*left),
                self.clock.after(sooner.resets_in)
            ),
            Say::LimitRose { .. } | Say::Unread(_) | Say::SilentUntilReset => return None,
        })
    }

    pub(super) fn on_the_way_in_numbers(
        &self,
        say: &Say,
        asked: &crate::gate::Options,
    ) -> Option<String> {
        Some(match say {
            Say::LoginMoved { to, was } => format!(
                "the login moved to {} and Pacer's data still says {} — waiting for it to follow \
                 before judging the new login…",
                short(to),
                shorts(was)
            ),
            Say::SwitchedFull { from, to, stop } => format!(
                "account switched ({} → {}), but {}.",
                short(from),
                short(to),
                self.reason(stop)
            ),
            Say::SwitchedShort { from, stop, needed } => format!(
                "account switched ({} → {}), but {}{} — holding for more room or its reset in \
                 ~{} ({}).",
                short(from),
                short(&stop.account),
                self.reason(stop),
                runway(needed),
                human(stop.resets_in),
                self.clock.after(stop.resets_in)
            ),
            Say::Waiting { stop, left, room } => {
                let room = room.map(|at| format!("{}; waiting for the switch, or ", self.room(at)));
                format!(
                    "{} — {}~{} for reset ({})…",
                    self.reason(stop),
                    room.unwrap_or("waiting ".to_owned()),
                    human(*left),
                    self.clock.after(*left)
                )
            }
            Say::LimitRose {
                label,
                percent: used,
                limit,
                held,
            } => format!(
                "{label} at {}% would pass the limit now ({}%), but it paused at {}% — holding \
                 until that window resets or falls below it.",
                percent(*used),
                number(*limit),
                number(*held)
            ),
            Say::WaitingForSwitch { stop, left } => format!(
                "{} — the account switcher has a login with room; waiting up to {} for the switch \
                 (the window itself resets {})…",
                self.reason(stop),
                human(asked.switch_grace),
                self.clock.after(*left)
            ),
            Say::WaitingForRoom {
                stop,
                left,
                at,
                within,
            } => format!(
                "{} — {}; waiting up to {} for the switch (the window itself resets {})…",
                self.reason(stop),
                self.room(*at),
                human(*within),
                self.clock.after(*left)
            ),
            Say::WaitingForAnswer { stop, left, within } => format!(
                "{} — the account switcher has not answered this limit yet; waiting up to {} for \
                 a switch or its next room (the window itself resets {})…",
                self.reason(stop),
                human(*within),
                self.clock.after(*left)
            ),
            Say::WaitingForSooner { stop, left, sooner } => format!(
                "{} and resets in {} — beyond max-wait. {} is at its limit too and resets in {}: \
                 holding until then ({})…",
                self.reason(stop),
                human(*left),
                self.name_of(sooner),
                human(sooner.resets_in),
                self.clock.after(sooner.resets_in)
            ),
            Say::Unread(_) | Say::SilentUntilReset => return None,
        })
    }
}

/// Where the points a new login needs come from: 20 minutes of work at a burn.
fn runway(needed: &Headroom) -> String {
    let Some((burn, from_old)) = needed.burn else {
        return String::new();
    };
    let whose = if from_old { "the old login's " } else { "" };
    format!(" (20m at {whose}{burn:.0}%/h)")
}
