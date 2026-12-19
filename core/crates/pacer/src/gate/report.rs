//! The commands that answer people's and programs' questions (O1 to O4).

use pacer_domain::gate::{Counts, State, Window, judge_logins, same_login, watches};

use super::others::{Others, or_null};
use super::pacing::Pacing;
use super::say::LONG_OVER;
use super::settings::EVERY_LOGIN;
use super::sight::{Sight, burns};
use super::words::{exact, human, number, percent, short, signed, stamp};
use super::{Exit, GO, Gate, exit_of};

const FOR_PEOPLE: &str = "pacer: gate-only pacing — these numbers answer the user's question. \
     They never choose a model, fan-out width or scope; `pacer gate` decides when to stop.";

/// Of the column with the names of the limits, when none of them is longer.
const NAME_WIDTH: usize = 10;

/// Over less time a burn cannot be measured, so there is none beside the level.
const BURN_NEEDS: i64 = 300;
/// Two burns that differ by more than this many points an hour are both told.
const BURNS_DIFFER: f64 = 5.0;

impl Gate<'_> {
    pub fn report(&mut self) -> Result<Exit, Exit> {
        let sight = self.read_or_tell()?;
        self.check_window(&sight, false)?;
        let mut lines = vec![];
        if self.pacing == Pacing::Gate {
            lines.push(FOR_PEOPLE.to_owned());
        }
        let asides = [self.settings.model_note.clone(), self.told(&sight).doubt()];
        let asides = asides.iter().filter(|aside| !aside.is_empty());
        lines.extend(asides.map(|aside| format!("pace: {aside}")));
        let windows = self.chosen(&sight);
        let names = windows.iter().map(|window| window.label.chars().count());
        let width = names.max().unwrap_or_default().max(NAME_WIDTH);
        let windows = windows.into_iter();
        lines.extend(windows.map(|window| self.line(window, &sight, width)));
        // Who read only this login's windows took them for all there is.
        lines.extend(Others::of(&sight).map(|others| others.line(self.clock())));
        if let Some(heartbeat) = sight.heartbeat.as_ref().filter(|_| sight.follows_login) {
            let line = if heartbeat.expects_switch(&sight.accounts()) {
                "rotation: on — at this login's limit the account switcher moves sessions to a \
                 login with room"
            } else if heartbeat.holding {
                "rotation: on, holding — no login has room to move to"
            } else {
                "rotation: on, no target — no login has room to move to"
            };
            lines.push(line.to_owned());
        }
        self.out(&lines.join("\n"));
        Ok(GO)
    }

    fn chosen<'b>(&self, sight: &'b Sight) -> Vec<&'b Window> {
        let wanted = &self.settings.window;
        let chosen = |window: &&Window| watches(wanted, &window.label, &window.id);
        sight.windows.iter().filter(chosen).collect()
    }

    /// `5h           41% used · +3%/h now · resets in 1h 40m  (Wed 10:40 AM)`
    fn line(&self, window: &Window, sight: &Sight, width: usize) -> String {
        let whose = if sight.accounts().len() > 1 {
            format!("{:<8} ", short(&window.account))
        } else {
            String::new()
        };
        let name = format!("{whose}{:<width$}", window.label);
        let used = percent(window.percent);
        if let Some(over) = window.resets_in.filter(|seconds| *seconds < -LONG_OVER) {
            let (reset, at) = (human(-over), self.clock().after(over));
            return format!("{name} reset {reset} ago ({at}); not read since, then {used}% used");
        }
        let mut rate = String::new();
        if let Some(burn) = window.half_hour {
            rate = format!(" · {}%/h now", signed(burn));
            if let Some(recent) = window.ten_minutes.filter(|n| n - burn > BURNS_DIFFER) {
                rate += &format!(" ({} last 10m)", signed(recent));
            }
        }
        let read_for = match window.read_for {
            Some(seconds) if (0..60).contains(&seconds) => " · read for under 1 min".to_owned(),
            Some(seconds) if (60..BURN_NEEDS).contains(&seconds) => {
                format!(" · read for {} min", seconds / 60)
            }
            _ => String::new(),
        };
        let binds = match &window.counts {
            counts if self.settings.model().is_bound_by(counts) => String::new(),
            Counts::SomeModel => "  — binds one model, which Pacer does not know".to_owned(),
            _ => format!("  — binds {} only", window.label),
        };
        let refusing = if window.refusing {
            " · requests over it are being refused"
        } else {
            ""
        };
        let left = window.resets_in.map(|seconds| seconds.max(0));
        let (left, at) = (human(left), self.clock().after(left));
        format!(
            "{name} {used:>4}% used{rate}{read_for}{refusing} · resets in {left:<7} ({at}){binds}"
        )
    }

    pub fn json(&mut self) -> Result<Exit, Exit> {
        let sight = match self.read() {
            Ok(sight) => sight,
            Err(trouble) => {
                let reason = trouble.name();
                self.out(&format!("{{\"ok\": false, \"reason\": \"{reason}\"}}"));
                return Err(exit_of(&trouble));
            }
        };
        self.check_window(&sight, false)?;
        let windows = self.chosen(&sight);

        let quoted = |text: &str| format!("\"{text}\"");
        let null = || "null".to_owned();
        let account = windows.first().map(|window| window.account.as_str());
        let account = account.filter(|account| !account.is_empty());
        let session = &sight.session;
        let is_own = account.is_some() && account == session.account.as_deref();
        let since = session.since.filter(|_| is_own);
        let mut text = format!(
            "{{\n  \"ok\": true,\n  \"at\": \"{}\",\n  \"account\": {},\n  \"accountSince\": {},\n",
            stamp(self.io.now()),
            account.map_or_else(null, quoted),
            since.map_or_else(null, |since| quoted(&stamp(since))),
        );
        let doubt: Vec<_> = session.may_still_bill.iter().map(|id| quoted(id)).collect();
        if !doubt.is_empty() {
            text += &format!("  \"mayStillBill\": [{}],\n", doubt.join(", "));
        }
        if let Some(others) = Others::of(&sight) {
            text += &format!("  \"otherAccounts\": {},\n", others.json());
        }
        let lines: Vec<_> = windows.iter().map(|window| self.member(window)).collect();
        text += &format!("  \"windows\": [\n{}", lines.join(",\n"));
        text += if lines.is_empty() { "" } else { "\n" };
        self.out(&format!("{text}  ]\n}}"));
        Ok(GO)
    }

    fn member(&self, window: &Window) -> String {
        let rate = |burn: Option<f64>| burn.map_or_else(|| "null".to_owned(), exact);
        let recent = window.ten_minutes.map_or(String::new(), |burn| {
            format!("\"shortBurnPercentPerHour\": {}, ", exact(burn))
        });
        // Only when there is one, as the Mac app never says it.
        let refusing = if window.refusing {
            "\"refusing\": true, "
        } else {
            ""
        };
        let model = match &window.counts {
            Counts::Everything => "",
            Counts::Models(_) => &window.label,
            Counts::SomeModel => "unknown",
        };
        format!(
            "    {{\"account\": \"{}\", \"identity\": \"{}\", \"label\": \"{}\", \"model\": \"{}\", \
             \"usedPercent\": {}, {refusing}\"resetsInSeconds\": {}, \"willHitLimit\": false, \
             \"hitEtaSeconds\": null, \"burnPercentPerHour\": null, \
             \"recentBurnPercentPerHour\": {}, {recent}\"sampleAgeSeconds\": {}, \
             \"safeLimit\": {}, \"binds\": {}}}",
            window.account,
            window.id,
            window.label,
            model,
            number(window.percent),
            or_null(window.resets_in.map(|seconds| seconds.max(0))),
            rate(window.half_hour),
            or_null(window.read_ago),
            window.safe_limit(),
            self.settings.model().is_bound_by(&window.counts)
        )
    }

    /// The limit of each window that binds, for scripts (L4).
    pub fn safecap(&mut self) -> Result<Exit, Exit> {
        let sight = self.read_or_tell()?;
        self.check_window(&sight, true)?;
        if !self.settings.model_note.is_empty() {
            let note = format!("pace: {}", self.settings.model_note);
            self.err(&note);
        }
        for window in &sight.binding {
            let limit = number(window.limit(self.settings.bar()));
            self.out(&format!("{:<10} {limit}", window.label));
        }
        Ok(GO)
    }

    /// Every login, whatever this work uses.
    pub fn accounts(&mut self) -> Result<Exit, Exit> {
        self.settings.account = EVERY_LOGIN.to_owned();
        self.hurried = true;
        let sight = self.read_or_tell()?;
        let (windows, logins) = (&sight.all.windows, &sight.all.logins);
        let mut accounts: Vec<&str> = logins.iter().map(|login| login.account.as_str()).collect();
        let others = sight.accounts().into_iter();
        let others: Vec<_> = others.filter(|id| !accounts.contains(id)).collect();
        accounts.extend(others);

        // Whether a switch to it would have room for the work on the one that is active.
        let active = logins.iter().find(|login| login.active);
        let active = active.map(|login| login.account.as_str());
        let is_active = |account: &str| active == Some(account);
        let leaving = burns(windows.iter().filter(|window| is_active(&window.account)));
        let judged = judge_logins(windows, &leaving, self.settings.headroom.fixed());
        let heartbeat = sight.heartbeat.as_ref();
        let targets = heartbeat.map_or(&[][..], |heartbeat| &heartbeat.targets);

        let mut lines = vec![];
        if self.pacing == Pacing::Gate {
            lines.push(FOR_PEOPLE.to_owned());
        }
        lines.push(counted(accounts.len(), "account"));
        for account in &accounts {
            let login = logins.iter().find(|login| login.account == *account);
            let plan = login.map(|login| login.plan.as_str());
            let plan = plan.filter(|plan| !plan.is_empty());
            lines.push(format!(
                "\n  {:<10} {}{}",
                short(account),
                plan.unwrap_or("plan unknown"),
                if is_active(account) {
                    " · active login"
                } else {
                    ""
                }
            ));
            let sessions = login.map_or(0, |login| login.sessions);
            lines.push(format!(
                "    {} drawing on it now",
                counted(sessions, "session")
            ));
            let own = windows.iter().filter(|window| window.account == *account);
            let levels: Vec<_> = own
                .map(|window| format!("{} {}%", window.label, (window.percent + 0.5).floor()))
                .collect();
            if !levels.is_empty() {
                lines.push(format!("    {}", levels.join("  ")));
            }
            let judged = judged.iter().find(|login| login.account == *account);
            let Some(login) = judged.filter(|_| accounts.len() > 1) else {
                continue;
            };
            let state = match (login.state, login.free_in) {
                (State::Room, _) => "room".to_owned(),
                (State::Near, _) => "near its limit".to_owned(),
                (State::Spent, None) => "spent".to_owned(),
                (State::Spent, Some(left)) => {
                    format!("spent until {}", self.clock().until(left))
                }
            };
            let is_target = targets.iter().any(|target| same_login(account, target));
            let target = if is_target && !is_active(account) {
                " · rotation target"
            } else {
                ""
            };
            lines.push(format!("    {state}{target}"));
        }
        lines.push(
            "\nA window is account-wide: every session on a login draws on it. With several \
             logins, no one login's % is the machine's capacity."
                .to_owned(),
        );
        self.out(&lines.join("\n"));
        Ok(GO)
    }

    fn read_or_tell(&mut self) -> Result<Sight, Exit> {
        self.read().map_err(|trouble| {
            self.tell(&trouble);
            exit_of(&trouble)
        })
    }
}

/// `1 account`, `2 accounts`
fn counted(number: usize, what: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {what}{plural}")
}
