//! What a verdict says. Agents and scripts read these lines, so the recorded cases
//! decide every word of them.

use pacer_domain::UtcMs;
use pacer_domain::gate::{
    Counts, Model, NextRoom, Outlook, ROOM_GRACE_MS, Stop, Why, Window, full, go_end, watches,
};

use super::options::CapText;
use super::others::Others;
use super::pacing::Pacing;
use super::settings::Settings;
use super::sight::{Sight, Whose, accounts};
use super::words::{Clock, human, number, percent, short, shorts, utc_clock};

/// A login's windows that ended this many seconds ago and were not read since tell
/// nothing any more.
const LONG_OVER: i64 = 300;

/// One look and the settings it is judged by, to be told.
pub struct Told<'a> {
    pub settings: &'a Settings,
    pub sight: &'a Sight,
    pub pacing: Pacing,
    /// Inside a session of Claude Code.
    pub in_session: bool,
    pub clock: Clock<'a>,
    pub max_wait: i64,
    pub max_age: i64,
    /// This work runs only while there is spare capacity on another login (H1).
    pub for_spare: bool,
}

/// What a switch of login would do for a pause, and the room its switcher names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prospect {
    pub outlook: Outlook,
    pub room: Option<NextRoom>,
}

impl Told<'_> {
    pub fn gate_only(&self) -> bool {
        self.pacing == Pacing::Gate
    }

    /// `pace: GO …`. It holds until `until` when that is sooner than usual.
    pub fn go(&self, until: Option<UtcMs>) -> String {
        let asides = [
            self.model_note(),
            self.doubt_note(),
            self.guess_note(),
            self.ahead_note(),
            self.full_of_another_model(),
            self.old_readings(),
            self.spare_note(),
        ]
        .concat();
        if self.gate_only() {
            // A percentage here is what agents planned with.
            return format!("pace: GO.{asides}");
        }
        let hint = if self.in_session {
            " Informed pacing is on: the pacer skill's planning.md applies."
        } else {
            ""
        };
        let (levels, until) = (self.levels(), self.until(until));
        format!("pace: GO — {levels}.{until}{asides}{hint}")
    }

    /// `5h 41%, 7d 30% (safe limit 5h 98%, 7d 98%)`
    pub fn levels(&self) -> String {
        if self.sight.binding.is_empty() {
            return self.summary();
        }
        format!("{} ({})", self.summary(), self.limits())
    }

    /// `5h 41%, 7d 30%`
    pub fn summary(&self) -> String {
        let one = |window: &Window| {
            let name = format!("{}{}", self.tag(window), window.label);
            if window.resets_in.is_some_and(|seconds| seconds < -LONG_OVER) {
                return format!("{name} reset since it was read");
            }
            format!("{name} {:.0}%", window.percent)
        };
        let all: Vec<_> = self.sight.binding.iter().map(one).collect();
        if all.is_empty() {
            return "no level of a window that counts".to_owned();
        }
        all.join(", ")
    }

    fn limits(&self) -> String {
        let margin = self.settings.margin;
        let less = if margin > 0 {
            format!(" − {margin}")
        } else {
            String::new()
        };
        let one = |window: &Window| {
            let (tag, label) = (self.tag(window), &window.label);
            format!("{tag}{label} {}%{less}", window.safe_limit())
        };
        let safe: Vec<_> = self.sight.binding.iter().map(one).collect();
        let safe = format!("safe limit {}", safe.join(", "));
        match &self.settings.cap {
            CapText::Safe => safe,
            CapText::At(cap, _) if margin > 0 => format!("cap {cap}%, {safe}"),
            CapText::At(cap, _) => format!("cap {cap}%"),
        }
    }

    /// Whose a window is, when there are several it could be.
    fn tag(&self, window: &Window) -> String {
        if accounts(&self.sight.binding).len() > 1 {
            format!("{} ", short(&window.account))
        } else {
            String::new()
        }
    }

    fn until(&self, until: Option<UtcMs>) -> String {
        let end = go_end(&self.sight.binding, self.settings.bar());
        let sooner = end.filter(|end| end.after < self.max_age as f64);
        let (Some(until), Some(end)) = (until, sooner) else {
            return String::new();
        };
        format!(
            " Good until {}: {} reaches its {}% limit in ~{} at {:.0}%/h.",
            utc_clock(until),
            end.label,
            number(end.limit),
            human(end.after.round() as i64),
            end.burn
        )
    }

    pub fn model_note(&self) -> String {
        aside(&self.settings.model_note)
    }

    pub fn doubt_note(&self) -> String {
        aside(&self.doubt())
    }

    /// Why more than one login is judged for one session (W2).
    pub fn doubt(&self) -> String {
        let session = &self.sight.session;
        let others = &session.may_still_bill;
        if others.is_empty() || self.sight.accounts().len() < 2 {
            return String::new();
        }
        let own = short(session.account.as_deref().unwrap_or_default());
        let Some(when) = session.may_still_bill_since else {
            return format!(
                "judged on every login this session may be billing: it was last heard on {own}, \
                 and since then it showed limits of {}, without a word on when they were read",
                shorts(others),
            );
        };
        let when = utc_clock(when);
        if let Some(refused) = session.refused {
            return format!(
                "judged on every login this session may be billing: the login moved to {own} at \
                 {when}, and at {} {} still refused a request of this session",
                utc_clock(refused),
                shorts(others),
            );
        }
        format!(
            "judged on every login this session may be billing: the login moved to {own} at {when} \
             without a switch that running sessions follow, and this session was running before \
             it, so it may still be on {}; switching away and back with an account switcher moves \
             every session",
            shorts(others),
        )
    }

    /// That the limit can be another login's than the session has now.
    fn before_note(&self, stop: &Stop) -> String {
        let before = self.sight.session.before.as_ref();
        if before != Some(&stop.account) {
            return String::new();
        }
        aside(&format!(
            "this session used that login before it was resumed{}, and Pacer cannot tell which \
             one it has now",
            match &*stop.account {
                "" => String::new(),
                account => format!(", {}", short(account)),
            }
        ))
    }

    /// That nothing said whose limits to judge, when there are several logins.
    pub fn guess_note(&self) -> String {
        let logins = self.sight.all.logins.len();
        let judged = self.sight.accounts().len();
        let guessed = match self.sight.whose {
            Whose::Named(_) | Whose::Session(_) => false,
            Whose::Folder(_) => judged > 1,
            Whose::Default | Whose::Every => true,
        };
        if !guessed || logins <= 1 {
            return String::new();
        }
        // The same words under a go and under a pause.
        let goes_by = if judged > 1 {
            "every one of them, and the one nearest its limit decides"
        } else {
            "the active login, which may be the wrong one"
        };
        format!(
            " ({logins} logins are signed in, and Pacer cannot tell which one this session uses. \
             This goes by {goes_by}; pass --account to name the right one)"
        )
    }

    pub fn ahead_note(&self) -> String {
        let Some(login) = &self.sight.ahead else {
            return String::new();
        };
        let judged = self.sight.accounts().join(",");
        format!(
            " (the login moved to {} moments ago and Pacer's data still says {}; judged on that, \
             re-gating within a minute)",
            short(login),
            short(&judged)
        )
    }

    /// The agents' plugin knows by `spare capacity` that it has to ask again soon.
    fn spare_note(&self) -> String {
        match self.for_spare {
            true => aside(
                "work in this folder runs only while there is spare capacity on another login",
            ),
            false => String::new(),
        }
    }

    /// That a limit is full which this work may not draw on, for all anyone knows. It would
    /// be refused if it does.
    fn full_of_another_model(&self) -> String {
        let windows = self.sight.windows.iter();
        let windows = windows.filter(|window| window.counts == Counts::SomeModel);
        let chosen = windows.filter(|it| watches(&self.settings.window, &it.label, &it.id));
        let unknown: Vec<_> = chosen.cloned().collect();
        if unknown.is_empty() || self.settings.model() == Model::Any {
            return String::new();
        }
        let full = full(&unknown, self.settings.bar());
        aside(match full.len() {
            0 => "",
            1 => "a limit of one model is full, and Pacer does not know which model it is",
            _ => "limits of single models are full, and Pacer does not know which models they are",
        })
    }

    /// That a limit was not read for longer than a verdict lasts.
    fn old_readings(&self) -> String {
        let old = self.sight.binding.iter().filter_map(|window| {
            let age = window.read_ago.filter(|age| *age > self.max_age)?;
            Some(format!(
                "the {} reading is {} old",
                window.label,
                human(age)
            ))
        });
        aside(&old.collect::<Vec<_>>().join(", "))
    }

    /// Why a window makes work stop: `5h at 98% >= safe limit 95%`.
    pub fn reason(&self, stop: &Stop) -> String {
        let used = percent(stop.percent);
        let name = self.name_of(stop);
        match stop.why {
            Why::Room(points) => {
                let limit = stop.limit + points as f64;
                let left = percent((limit - stop.percent).max(0.0));
                format!(
                    "{} at {used}% on {} is {left} points below its {}% limit, short of the \
                     {points} a resume needs",
                    stop.label,
                    short(&stop.account),
                    number(limit)
                )
            }
            Why::Refused => {
                format!("{name} at {used}%, and requests over it are being refused")
            }
            Why::Limit => {
                let margin = self.settings.margin;
                let limit = match &self.settings.cap {
                    CapText::At(cap, _) if !stop.from_safe => format!("cap {cap}%"),
                    _ if margin > 0 => format!("safe limit {}% − {margin}", stop.safe),
                    _ => format!("safe limit {}%", number(stop.limit)),
                };
                format!("{name} at {used}% >= {limit}")
            }
        }
    }

    /// The window, and whose it is when there are several.
    pub fn name_of(&self, stop: &Stop) -> String {
        if accounts(&self.sight.binding).len() > 1 {
            format!("{} on {}", stop.label, short(&stop.account))
        } else {
            stop.label.clone()
        }
    }

    /// `pace: PAUSE …`
    pub fn pause(&self, stop: &Stop, prospect: Prospect) -> String {
        let asides = [
            self.model_note(),
            self.doubt_note(),
            self.ahead_note(),
            self.guess_note(),
            self.before_note(stop),
        ]
        .concat();
        if self.gate_only() {
            return format!("pace: PAUSE — {}{asides}", self.what_to_do(stop, prospect));
        }
        let earliest = if stop.others_undated {
            " Another window at its limit has no known reset, so this is the earliest it ends."
        } else {
            ""
        };
        format!(
            "pace: PAUSE — {}, resets in {} ({}).{earliest}{asides}",
            self.reason(stop),
            human(stop.resets_in),
            self.clock.after(stop.resets_in)
        )
    }

    fn what_to_do(&self, stop: &Stop, prospect: Prospect) -> String {
        let session = &self.sight.session;
        let own = session.account.iter().chain(&session.may_still_bill);
        let is_own = own.into_iter().any(|account| *account == stop.account);
        let who = if self.sight.accounts().len() > 1 && !is_own {
            format!("login {}", short(&stop.account))
        } else {
            "this login".to_owned()
        };
        let clock = self.clock.after(stop.resets_in);
        let full = format!("{who} is at its limit");
        // Nothing says when this one ends, so "it resumes then" would be a promise.
        if stop.others_undated {
            return format!(
                "{full} until {clock} at the earliest; another window at its limit has no known \
                 reset. Checkpoint, stop, and tell the user."
            );
        }
        let wait = "Checkpoint, then run `pacer wait` in the background: it resumes";
        let beyond = stop.resets_in.is_some_and(|left| left > self.max_wait);
        match (prospect.outlook, prospect.room) {
            (Outlook::Expected, _) => format!(
                "{full}, and the account switcher has a login with room to move to. {wait} on the \
                 switch."
            ),
            (Outlook::Later, room) => {
                let room = room.map(|room| format!("; {}", self.room(room.at)));
                let or = if beyond { "" } else { " or at the reset" };
                let room = room.unwrap_or_default();
                format!("{full} until {clock}{room}. {wait} on the switch{or}.")
            }
            // Never "longer than a wait sleeps through": the switcher may yet move.
            (Outlook::Pending, _) => {
                let then = if beyond {
                    format!(", or says within {} that none is coming", answer_wait())
                } else {
                    " or at the reset".to_owned()
                };
                format!(
                    "{full} until {clock}, and the account switcher has not answered it yet. \
                     {wait} on a switch{then}."
                )
            }
            (Outlook::Possible, _) if beyond => format!(
                "{full} until {clock}; another login has room, and a switch to it ends the pause. \
                 Checkpoint, stop, and tell the user both."
            ),
            (Outlook::Possible, _) => format!(
                "{full}; another login has room, and a switch to it ends the pause. Checkpoint, \
                 tell the user, then run `pacer wait` in the background: it resumes on a switch or \
                 when the limit resets ({clock})."
            ),
            (Outlook::None, Some(room)) if beyond => format!(
                "{full} until {clock}; {}, later than a wait holds for. Checkpoint, stop, and tell \
                 the user when room is back.",
                self.room(room.at)
            ),
            (Outlook::None, _) if beyond => format!(
                "{full} until {clock}, longer than a wait sleeps through. Checkpoint, stop, and \
                 tell the user when it resets."
            ),
            (Outlook::None, _) => format!("{full} until {clock}. {wait} then."),
        }
    }

    /// When the switcher expects a login with room.
    pub fn room(&self, at: UtcMs) -> String {
        let at = self.clock.at(at);
        format!("another login in the rotation should have room {at} (switcher)")
    }

    /// The line about the other logins under a pause. `name_room` is for the first line
    /// that could name a room that is too far off.
    pub fn others(&self, prospect: Prospect, name_room: bool) -> Option<String> {
        // Work that stays on its login has nothing to gain from them.
        let others = Others::of(self.sight).filter(|_| self.sight.follows_login)?;
        let more = match (prospect.outlook, prospect.room) {
            (Outlook::Expected, _) => {
                " — the account switcher has a target with room; `pacer wait` resumes on the \
                 switch"
                    .to_owned()
            }
            (Outlook::Later, Some(room)) => {
                format!(
                    " — {}; `pacer wait` holds for the switch",
                    self.room(room.at)
                )
            }
            (Outlook::Possible, _) => " — a switch to one ends this pause".to_owned(),
            (Outlook::Pending, _) => format!(
                " — the account switcher has not answered this limit yet; `pacer wait` holds up \
                 to {} for its answer",
                answer_wait()
            ),
            (Outlook::None, Some(room)) if name_room && !room.holds => {
                format!(" — {}, later than a wait holds for", self.room(room.at))
            }
            _ => String::new(),
        };
        Some(format!("{}{more}", others.line(self.clock)))
    }
}

/// For how long a wait holds for a switcher that has not answered a limit (R4).
pub fn answer_wait() -> String {
    human(ROOM_GRACE_MS / 1000)
}

pub fn aside(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!(" ({text})")
    }
}
