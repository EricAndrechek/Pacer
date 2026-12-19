//! What the commands ask of the world: what Pacer knows, the time, and somewhere to
//! write. A recorded case stands in for all of it in the tests.

use pacer_domain::UtcMs;
use pacer_domain::gate::{Unread, Window};

/// What Pacer knows when it is asked.
pub trait Known {
    /// Every limit of every login.
    fn limits(&mut self, now: UtcMs) -> Result<Limits, Trouble>;

    /// `None` when nothing was heard of it yet.
    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session>;

    /// The login that sessions use which have none of their own.
    fn default_login(&mut self, now: UtcMs) -> Option<DefaultLogin>;

    /// The login of a Claude Code configuration folder.
    fn profile(&mut self, folder: &str) -> Option<String>;

    /// There is an answer, and no limits in it.
    fn nothing_read(&self) -> String {
        "pace: Pacer has read no limits here yet. Claude Code tells them with its first answer \
         to a session, when Pacer's plugin or statusline step is installed. Proceeding ungated."
            .to_owned()
    }

    fn no_such_account(&self, asked: &str, known: &[&str]) -> String {
        let known = known.join(", ");
        format!("pace: Unknown account \"{asked}\". Known: {known}. NOT gating.")
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    pub windows: Vec<Window>,
    /// Every login that is known, with limits or without.
    pub logins: Vec<Login>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub account: String,
    /// Empty when nobody knows.
    pub plan: String,
    /// The machine is signed in with it.
    pub active: bool,
    /// How many work with it now.
    pub sessions: usize,
}

/// Why there are no limits to judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub kind: Unread,
    /// Whole sentences for whoever asked.
    pub words: String,
    /// Asking again in a moment may be enough.
    pub passes: bool,
}

impl Trouble {
    pub fn name(&self) -> &'static str {
        unread_word(self.kind)
    }

    /// The first two are for whoever set this up, and gating goes on without them.
    pub fn is_for_the_user(&self) -> bool {
        matches!(self.kind, Unread::Refused | Unread::BadToken)
    }
}

/// What a verdict on file calls it.
pub fn unread_word(why: Unread) -> &'static str {
    match why {
        Unread::Silent => "off",
        Unread::Empty => "empty",
        Unread::Refused => "http",
        Unread::BadToken => "auth",
    }
}

/// What is known of one session of Claude Code.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// Who pays for its next request.
    pub account: Option<String>,
    /// Since when the machine has been on that login. `None` for a session with a
    /// login of its own, which no switch moves.
    pub since: Option<UtcMs>,
    /// The models it runs now, the latest first.
    pub models: Vec<String>,
    /// Logins it may still use, having begun before the last one changed.
    pub may_still_bill: Vec<String>,
    pub may_still_bill_since: Option<UtcMs>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultLogin {
    pub account: String,
    pub changed: UtcMs,
}

/// The terminal and the clock.
pub trait Io {
    fn out(&mut self, text: &str);
    fn err(&mut self, text: &str);
    fn now(&self) -> UtcMs;
    /// Waits for so many seconds.
    fn sleep(&mut self, seconds: f64);
    /// The same, but it may come back as soon as there is something new to read, and
    /// when `or_at` comes.
    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>) {
        let _ = or_at;
        self.sleep(seconds as f64);
    }
}
