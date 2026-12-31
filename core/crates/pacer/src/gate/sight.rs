//! One look at the limits, narrowed to the logins and the model that this work uses.

use std::collections::BTreeMap;

use pacer_domain::UtcMs;
use pacer_domain::gate::{
    self, Counts, Heartbeat, Look, Model, Unread, Window, judge_logins, pause, watches,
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
/// The same for the request that asks: a daemon stores it five seconds late at the most.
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
        self.read_in(self.asked.retries)
    }

    fn read_in(&mut self, tries: i64) -> Result<Sight, Trouble> {
        let hurried = self.hurried;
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
        let binding = self.binding(&windows);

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

    fn binding(&self, windows: &[Window]) -> Vec<Window> {
        let binding = windows.iter().filter(|window| self.binds(window));
        binding.cloned().collect()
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

    /// Seconds after a switch the limits are still those of the login before (A3). Looks
    /// again for a few of them, and says so when that was not enough.
    pub fn catch_up_with_login(&mut self, mut sight: Sight) -> Sight {
        let Some(login) = self.login_ahead(&sight, self.ago(CATCH_UP)) else {
            return sight;
        };
        for _ in 0..CATCH_UP_LOOKS {
            self.io.sleep(MOMENT);
            if let Ok(new) = self.read() {
                sight = new;
            }
            if !sight.follows_login || sight.is_of(&login) {
                return sight;
            }
        }
        sight.ahead = Some(login);
        sight
    }

    /// Whether this gate goes by the model that the session was last seen on (W4), as no request
    /// of now told it. Not for a window that somebody named: that can be of another model, and
    /// nothing would be left to judge. Nor for `--hold`, which judges as a wait does.
    pub fn can_go_by_the_last(&self, sight: &Sight) -> bool {
        let session = &sight.session;
        let is_known = !session.models.is_empty() || !session.last_models.is_empty();
        let is_any_window = matches!(self.settings.window.as_str(), "" | "all");
        self.settings.is_unknown() && is_known && is_any_window && !self.asked.hold
    }

    /// Goes by that model. It can be another one by now, and the request that asks tells: where
    /// the answer hangs on it, this looks for that for a few seconds, and in the same time for the
    /// limits of a login that just changed (A3). When Pacer answers no more, by what is known.
    pub fn go_by_the_last(&mut self, mut sight: Sight) -> Sight {
        let since = self.ago(CATCH_UP);
        for look in 0.. {
            self.find_model_in(&mut sight);
            sight.ahead = self.login_ahead(&sight, since);
            let is_behind = look < CATCH_UP_LOOKS && sight.ahead.is_some();
            let is_untold = look < REQUEST_LOOKS && self.awaits_request(&sight);
            if !is_behind && !is_untold {
                break;
            }
            self.io.sleep(MOMENT);
            match self.read_in(1) {
                Ok(new) => sight = new,
                Err(_) => break,
            }
        }
        sight
    }

    /// What the session runs by now, or else what it was last seen on. Where nobody can say either
    /// any more, as without a daemon, that stays as it was.
    ///
    /// Of several nobody knows which one asks. Where one of them is at its own limit this lets
    /// nobody go whom it would have stopped before it looked.
    fn find_model_in(&mut self, sight: &mut Sight) {
        let Session {
            models,
            last_models,
            ..
        } = &sight.session;
        let is_last = models.is_empty();
        let runs = if is_last { last_models } else { models };
        let named: Vec<_> = runs.iter().cloned().map(Model::Named).collect();
        let is_one_full = named.len() > 1
            && self.is_full(sight, |counts| {
                *counts != Counts::Everything && named.iter().any(|model| model.is_bound_by(counts))
            });
        if is_one_full {
            self.settings.go_by_none_of(runs, is_last);
        } else if !runs.is_empty() {
            self.settings.go_by(runs, is_last);
        }
        sight.binding = self.binding(&sight.windows);
    }

    /// Whether the request that asks can still turn the answer: a model's own limit is full, and
    /// none that stops every model. Whoever else reads what a `status` finds out waits for three
    /// seconds (S5), so that looks for none. Without a daemon nobody would store it.
    fn awaits_request(&self, sight: &Sight) -> bool {
        let is_untold = self.settings.is_last && !sight.session.last_models.is_empty();
        is_untold
            && !self.has_lock
            && self.is_full(sight, |counts| matches!(counts, Counts::Models(_)))
            && !self.is_full(sight, |counts| *counts == Counts::Everything)
    }

    fn is_full(&self, sight: &Sight, of: impl Fn(&Counts) -> bool) -> bool {
        let windows = sight.windows.iter().filter(|window| of(&window.counts));
        let windows: Vec<_> = windows.cloned().collect();
        pause(&windows, self.settings.bar()).is_some()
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
        self.login_ahead(sight, self.ago(CATCH_UP.max(self.asked.switch_grace)))
    }

    /// So many seconds ago.
    fn ago(&self, seconds: i64) -> UtcMs {
        UtcMs(self.io.now().0 - seconds * 1000)
    }
}
