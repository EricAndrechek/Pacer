//! What the commands ask of the world: what Pacer knows, the time, and somewhere to
//! write. A recorded case stands in for all of it in the tests.

use std::path::{Path, PathBuf};

use pacer_domain::UtcMs;
use pacer_domain::gate::Unread;
pub use pacer_engine::limits::{DefaultLogin, Limits, Login, Session};

use super::Exit;

/// The folders whose work waits for spare capacity on another login (`spare.folders`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpareFolders {
    /// As somebody wrote them. Empty for nearly everybody.
    pub folders: Vec<String>,
    /// Where the session that was asked about began, as its transcript has it. Only looked for
    /// where there are such folders.
    pub began_in: Option<String>,
    /// Only the settings file could be read: nobody looked where the session began.
    pub by_file: bool,
}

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

    /// The folders whose work waits for spare capacity, and where the session `id` began.
    /// `None` where nobody can say.
    fn spare_folders(&mut self, id: Option<&str>, now: UtcMs) -> Option<SpareFolders>;

    /// Whether there may be more to know than at the last look.
    fn has_news(&mut self) -> bool {
        false
    }

    /// Sleeps until there may be news, `most` milliseconds at the longest, where something
    /// tells it of news: then whether there is. `None` where nothing does, without having
    /// slept: who rests then sleeps by the clock and asks [`Self::has_news`] now and again.
    fn news_within(&mut self, most: i64) -> Option<bool> {
        let _ = most;
        None
    }

    /// Nothing is asked for a while, as between two looks of a wait: what was kept to answer
    /// the questions of one moment can go.
    fn let_go(&mut self) {}

    /// The build of Pacer that runs here by now, where another one took the place of this one: for
    /// a wait, which goes on as that ([`Io::go_on_as`]). Told once of each, and then nothing is
    /// open any more.
    fn newer(&mut self) -> Option<PathBuf> {
        None
    }

    /// Something went wrong that makes an answer less sure. Told once.
    fn complaint(&mut self) -> Option<String> {
        None
    }

    /// Whether somebody stores what a session asks within seconds: a daemon that answers.
    fn stores_requests(&self) -> bool {
        false
    }

    /// The file that paused sessions wait on, where the daemon that answered the last look
    /// keeps it (`core/docs/gate.md`, "A wait with no process"). A pause hands it on.
    fn room_file(&self) -> Option<String> {
        None
    }

    /// There is an answer, and no limits in it.
    fn nothing_read(&self) -> String;

    fn no_such_account(&self, asked: &str, known: &[&str]) -> String {
        let known = known.join(", ");
        format!("pace: Unknown account \"{asked}\". Known: {known}. NOT gating.")
    }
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

/// The terminal and the clock.
pub trait Io {
    fn out(&mut self, text: &str);
    fn err(&mut self, text: &str);
    fn now(&self) -> UtcMs;
    /// Waits for so many seconds.
    fn sleep(&mut self, seconds: f64);
    /// The same, but it may come back as soon as `known` has something new to read, and
    /// when `or_at` comes.
    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, known: &mut dyn Known) {
        let _ = (or_at, known);
        self.sleep(seconds as f64);
    }
    /// Goes on as `program` in this same process, with the words and the variables it was started
    /// with and one more. It comes back only where that cannot be done, with nothing, or in a
    /// test, with how the wait is to end here.
    fn go_on_as(&mut self, program: &Path, variable: (&str, &str)) -> Option<Exit> {
        let _ = (program, variable);
        None
    }
    /// The folder that this one was started in, where that is known.
    fn folder(&self) -> Option<String> {
        None
    }
    /// Where `path`, which whoever started this one named, leads once its links are followed.
    /// `None` where it leads nowhere, or nobody here may look for them.
    fn without_links(&self, path: &str) -> Option<String> {
        let _ = path;
        None
    }
    /// The process that started this one, where there is such a thing. It changes when
    /// that one ends, as an orphan is given to another.
    fn parent(&self) -> Option<u32> {
        None
    }
    /// Whether whoever this is written for is still there. A daemon that runs a command for
    /// the small program is not, once that has closed its end: it runs the command again by
    /// itself.
    fn is_heard(&mut self) -> bool {
        true
    }
}
