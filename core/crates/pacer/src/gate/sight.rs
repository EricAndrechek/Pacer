//! One look at the limits, narrowed to the logins and the model that this work uses.

use std::collections::BTreeMap;

use pacer_domain::UtcMs;
use pacer_domain::gate::{
    self, Counts, Heartbeat, Look, Stop, Unread, Window, judge_logins, pause, watches,
};

use super::known::{Limits, Login, Session, Trouble};
use super::settings::EVERY_LOGIN;
use super::{Exit, Gate, rotation};

/// Whose limits are judged (W1, W2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Whose {
    /// The machine's, as nothing says more.
    #[default]
    Default,
    /// Named by the caller, by an id or the start of one.
    Named(String),
    /// Every one, because the caller said so or because nothing better is known.
    Every,
    /// What the session uses, its own login first. Several when it is in doubt.
    Session(Vec<String>),
    /// That of a configuration folder.
    Folder(String),
}

#[derive(Debug, Clone)]
pub struct Sight {
    pub now: UtcMs,
    /// Of the logins that are judged: every window, and those that bind this work.
    pub windows: Vec<Window>,
    pub binding: Vec<Window>,
    /// What this work ran at this look, where that is looked up.
    pub runs: Option<Vec<String>>,
    /// The other logins. `None` when all are judged.
    pub others: Option<Vec<gate::Login>>,
    /// Everything that was read, for who asks about more than this work.
    pub all: Limits,
    pub whose: Whose,
    pub session: Session,
    /// This work uses whatever login the machine is on.
    pub follows_login: bool,
    pub heartbeat: Option<Heartbeat>,
    /// The login the machine moved to, when the limits did not follow yet (A4).
    pub ahead: Option<String>,
}

impl Sight {
    /// The logins that are judged, in that order.
    pub fn accounts(&self) -> Vec<&str> {
        accounts(&self.windows)
    }

    pub fn is_of(&self, account: &str) -> bool {
        self.windows.iter().any(|window| window.account == account)
    }

    pub fn look<'a>(&'a self, login_ahead: Option<&'a str>) -> Look<'a> {
        Look {
            now: self.now,
            windows: &self.windows,
            binding: &self.binding,
            runs: self.runs.as_deref(),
            others: self.others.as_deref().unwrap_or_default(),
            follows_login: self.follows_login,
            heartbeat: self.heartbeat.as_ref(),
            login_ahead,
        }
    }
}

pub fn accounts(windows: &[Window]) -> Vec<&str> {
    let mut accounts: Vec<&str> = vec![];
    for window in windows {
        if !accounts.contains(&window.account.as_str()) {
            accounts.push(&window.account);
        }
    }
    accounts
}

/// How fast each window of a login fills that work may leave.
pub fn burns<'a>(windows: impl Iterator<Item = &'a Window>) -> BTreeMap<String, f64> {
    let mut burns = BTreeMap::new();
    for window in windows {
        if let Some(burn) = window.burn() {
            let fastest = burns.entry(window.id.clone()).or_insert(0.0_f64);
            *fastest = fastest.max(burn);
        }
    }
    burns
}

/// How long limits take to follow a switch, in seconds, and how often that is looked
/// at before they are judged as they are.
const CATCH_UP: i64 = 60;
const CATCH_UP_LOOKS: usize = 10;
/// The same for the request that asks: a daemon reads the transcripts at most five seconds late.
const REQUEST_LOOKS: usize = 12;
/// Between two of those looks, in seconds.
const MOMENT: f64 = 0.5;

impl Gate<'_> {
    /// Who asks, as far as that is known.
    pub fn find_session(&mut self) -> Session {
        let account = &self.settings.account;
        let id = self.env.get("CLAUDE_CODE_SESSION_ID");
        let wanted = account.is_empty() || account == EVERY_LOGIN;
        let id = id.filter(|_| wanted);
        id.and_then(|id| self.known.session(id, self.io.now()))
            .unwrap_or_default()
    }

    /// Whether it is a session that asks of which nothing is known yet, not even a request.
    pub fn is_new(&self, session: &Session) -> bool {
        let is_one = self.env.get("CLAUDE_CODE_SESSION_ID").is_some();
        let is_told = session.account.is_some() || !session.models.is_empty();
        is_one && self.settings.account.is_empty() && !is_told
    }

    fn whose(&self, session: &Session) -> Whose {
        let account = &self.settings.account;
        if account == EVERY_LOGIN {
            return Whose::Every;
        }
        if !account.is_empty() {
            return Whose::Named(account.clone());
        }
        if let Some(own) = &session.account {
            let mut all = vec![own.clone()];
            all.extend(session.may_still_bill.iter().cloned());
            return Whose::Session(all);
        }
        match self.env.get("CLAUDE_CONFIG_DIR") {
            Some(folder) => Whose::Folder(folder.to_owned()),
            None => Whose::Default,
        }
    }

    /// Reads the limits, and asks again when nobody answers.
    pub fn read(&mut self) -> Result<Sight, Trouble> {
        let (tries, hurried) = (self.asked.retries, self.hurried);
        let again =
            |trouble: &Trouble| trouble.kind == Unread::Silent && (trouble.passes || !hurried);
        let mut attempt = 1;
        // The limits are of this moment, and so is the look: a clock read again after
        // them can be hours on, when the computer slept meanwhile, and a window that
        // they have still full would seem to begin a pause of its own then.
        let (limits, now) = loop {
            let now = self.io.now();
            match self.known.limits(now) {
                Err(trouble) if again(&trouble) && attempt < tries => {
                    self.io.sleep(attempt as f64);
                    attempt += 1;
                }
                answer => break (answer?, now),
            }
        };
        if let Some(complaint) = self.known.complaint() {
            self.err(&format!("pace: {complaint}"));
        }
        let session = self.find_session();
        self.settings.find_model(&session);
        let whose = self.whose(&session);
        let windows = self.narrow(&limits, &whose)?;
        if windows.is_empty() {
            return Err(Trouble {
                kind: Unread::Empty,
                passes: false,
                words: self.known.nothing_read(),
            });
        }
        let settings = &self.settings;
        let binding = windows.iter().filter(|window| self.binds(window));
        let binding = binding.cloned().collect();

        let judged = accounts(&windows);
        let others: Vec<_> = limits
            .windows
            .iter()
            .filter(|window| !judged.contains(&window.account.as_str()))
            .cloned()
            .collect();
        let leaving = burns(windows.iter());
        let others = (settings.account != EVERY_LOGIN)
            .then(|| judge_logins(&others, &leaving, settings.headroom.fixed()));
        Ok(Sight {
            now,
            others,
            binding,
            runs: settings.auto.then(|| settings.runs.clone()),
            follows_login: self.follows_login(&session),
            heartbeat: rotation::read(self.env, now),
            windows,
            all: limits,
            whose,
            session,
            ahead: None,
        })
    }

    /// Whether a window stops this work: one that `--window` names, and that counts the model.
    pub fn binds(&self, window: &Window) -> bool {
        let settings = &self.settings;
        watches(&settings.window, &window.label, &window.id)
            && settings.model().is_bound_by(&window.counts)
    }

    pub fn follows_login(&self, session: &Session) -> bool {
        if !self.settings.account.is_empty() {
            return false;
        }
        match &session.account {
            Some(_) => session.since.is_some(),
            None => self.env.get("CLAUDE_CONFIG_DIR").is_none(),
        }
    }

    fn narrow(&mut self, limits: &Limits, whose: &Whose) -> Result<Vec<Window>, Trouble> {
        let wanted: Vec<String> = match whose {
            Whose::Every => return Ok(limits.windows.clone()),
            Whose::Session(accounts) => accounts.clone(),
            Whose::Named(start) => vec![self.named(limits, start)?],
            Whose::Folder(folder) => match self.known.profile(folder) {
                Some(account) => vec![account],
                None => return Ok(limits.windows.clone()),
            },
            Whose::Default => {
                let active = |login: &&Login| login.active;
                match limits.logins.iter().find(active) {
                    Some(login) => vec![login.account.clone()],
                    None => return Ok(limits.windows.clone()),
                }
            }
        };
        let of = |account: &String| {
            let mine = limits.windows.iter();
            mine.filter(move |window| window.account == *account)
                .cloned()
                .collect::<Vec<_>>()
        };
        Ok(wanted.iter().flat_map(of).collect())
    }

    fn named(&self, limits: &Limits, start: &str) -> Result<String, Trouble> {
        let mut known = accounts(&limits.windows);
        known.extend(limits.logins.iter().map(|login| login.account.as_str()));
        known.sort_unstable();
        known.dedup();
        let found = known.iter().filter(|id| id.starts_with(start));
        match (known.contains(&start), &found.collect::<Vec<_>>()[..]) {
            (true, _) => Ok(start.to_owned()),
            (false, [one]) => Ok((**one).to_owned()),
            _ => Err(Trouble {
                kind: Unread::Refused,
                passes: false,
                words: self.known.no_such_account(start, &known),
            }),
        }
    }

    /// A typo in `--window` must not pass for room (W5). That shows at the first look. The
    /// window that a wait is for can be gone later, when it has ended and the next one has
    /// not begun.
    pub fn check_window(&mut self, sight: &Sight, judging: bool) -> Result<(), Exit> {
        let wanted = self.settings.window.clone();
        if wanted.is_empty() || wanted == "all" {
            return Ok(());
        }
        let labels: Vec<_> = sight.windows.iter().map(|w| w.label.as_str()).collect();
        let available = labels.join(", ");
        let mut windows = sight.windows.iter();
        let problem = if !windows.any(|window| watches(&wanted, &window.label, &window.id)) {
            format!("--window '{wanted}' matches no window")
        } else if judging && sight.binding.is_empty() {
            let model = &self.settings.model;
            format!("--window '{wanted}' with --model '{model}' leaves no window to judge")
        } else {
            return Ok(());
        };
        self.err(&format!("pace: {problem}. Available: {available}"));
        Err(Exit(1))
    }

    /// Looks again for a few seconds for what is told that much late, and judges by what there is
    /// when that was not enough: the limits of the login that the machine just moved to, which the
    /// line says then (A3), and where `for_request` the request that tells what the session runs
    /// (W4). One time for both.
    pub fn catch_up(&mut self, mut sight: Sight, for_request: bool) -> Sight {
        let since = UtcMs(self.io.now().0 - CATCH_UP * 1000);
        for look in 0.. {
            let ahead = self.login_ahead(&sight, since);
            // Whoever holds a pause with no wait of its own asks again in a moment.
            sight.ahead = ahead.filter(|_| !self.asked.hold);
            let is_behind = sight.ahead.is_some() && look < CATCH_UP_LOOKS;
            let is_untold = for_request
                && self.settings.goes_by_the_last()
                && self.hangs_on_the_model(&sight, None);
            if !is_behind && !(is_untold && look < REQUEST_LOOKS) {
                break;
            }
            self.io.sleep(MOMENT);
            if let Ok(new) = self.read() {
                sight = new;
            }
        }
        sight
    }

    /// A wait that is about to end or to begin a pause, by a model that no request of now told: it
    /// looks again in a moment instead, as [`Self::catch_up`] does. `held` is the pause that it
    /// would hold to, and `looks` how often it did so.
    pub fn awaits_request(
        &mut self,
        sight: &Sight,
        held: Option<&Stop>,
        looks: &mut usize,
    ) -> bool {
        let is_untold = self.settings.is_untold && self.hangs_on_the_model(sight, held);
        if !is_untold || *looks == REQUEST_LOOKS {
            *looks = 0;
            return false;
        }
        *looks += 1;
        self.io.sleep(MOMENT);
        true
    }

    /// Whether another model could make it a go, or a pause: a model's own limit is full, or held to
    /// (`held`), and none of the whole login's.
    fn hangs_on_the_model(&self, sight: &Sight, held: Option<&Stop>) -> bool {
        let settings = &self.settings;
        let is_full = |of_all: bool| {
            let windows = sight.windows.iter();
            let windows = windows.filter(|it| (it.counts == Counts::Everything) == of_all);
            let watched = windows.filter(|it| watches(&settings.window, &it.label, &it.id));
            pause(&watched.cloned().collect::<Vec<_>>(), settings.bar()).is_some()
        };
        let is_own = held.map(|held| held.counts != Counts::Everything);
        !is_full(true) && is_own.unwrap_or_else(|| is_full(false))
    }

    /// The login the machine moved to after `since`, when `sight` is not of it.
    fn login_ahead(&mut self, sight: &Sight, since: UtcMs) -> Option<String> {
        if !sight.follows_login {
            return None;
        }
        let login = self.known.default_login(self.io.now())?;
        (login.changed > since && !sight.is_of(&login.account)).then_some(login.account)
    }

    pub fn login_ahead_of_wait(&mut self, sight: &Sight) -> Option<String> {
        let within = CATCH_UP.max(self.asked.switch_grace);
        let since = UtcMs(self.io.now().0 - within * 1000);
        self.login_ahead(sight, since)
    }
}
