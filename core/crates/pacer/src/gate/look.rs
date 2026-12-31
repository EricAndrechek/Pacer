//! One look at the limits, asked of the daemon in one question (`/v1/look`,
//! `core/docs/api.md`): what the daemon says, and how a command asks.
//!
//! Every session has a command that waits, and each of them opened the store and read it for
//! every look. The daemon has it open already, and the answer is what the command would have
//! read: it is worked out by the same code, from the same store, for the moment the command
//! asks about. What only the command knows it sends along: its session, the login it began
//! with, where a switcher says the machine is going, and the folder its login is in.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use pacer_api::SOCKET;
use pacer_client::each_read;
use pacer_daemon::answers::Answers;
use pacer_daemon::{Beside, LONGEST_WAIT_MS, Look, Looks};
use pacer_domain::gate::{Counts, Live, Window};
use pacer_domain::settings::{self, SettingName, SettingValue};
use pacer_domain::{AccountLink, Fact, ProviderId, SessionId, UtcMs};
use pacer_engine::limits::{Asked, Began, DefaultLogin, Limits, Login, Owners, Session};
use pacer_engine::{began_in, holds};
use pacer_ports::{Clock, Revision, Store, StoreResult};
use pacer_source_claude::Inbox;
use pacer_store_sqlite::SqliteStore;
use pacer_update::Program;
use serde::{Deserialize, Serialize};

use super::known::SpareFolders;
use super::terminal::{is_one_moment, look_again, waiting_in};
use super::{Env, rotation};
use crate::open::{INBOX, VERSION, trial};

/// What only limits and logins are wanted of (`only=`): the logins, or the mark alone.
const LOGINS: &str = "logins";
const MARK: &str = "mark";

/// For one look. The daemon answers from what it keeps, in a few milliseconds; while it
/// writes a long history it can take longer, and then the store is read here as before.
const PATIENCE: Duration = Duration::from_millis(400);
/// For news that was waited for to come, past the time that was asked for.
const PAST: Duration = Duration::from_secs(3);
/// The longest that a wait holds one question to the daemon, its answer included: one that
/// hangs keeps it from reading the store itself no longer than this, whatever its
/// `--interval`, which can be an hour.
const HELD: Duration = Duration::from_secs(60);

/// [`PATIENCE`], or what a test says in milliseconds: one that counts what a look costs counts
/// the same on a machine where the daemon takes longer than that.
fn patience() -> Duration {
    let said = trial("LOOK_PATIENCE_MS").and_then(|ms| ms.parse().ok());
    said.map_or(PATIENCE, Duration::from_millis)
}

/// [`HELD`], and no longer than the daemon keeps anyone with time for its answer; or what a
/// test says in milliseconds, which does not wait a minute for a daemon that hangs.
fn held() -> Duration {
    let said = trial("LOOK_HELD_MS").and_then(|ms| ms.parse().ok());
    let held = said.map_or(HELD, Duration::from_millis);
    let longest = Duration::from_millis(LONGEST_WAIT_MS.unsigned_abs()) + PAST;
    held.min(longest)
}

/// What the daemon says to one look.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Said {
    /// Of the Pacer that answers, for whoever reads the answer.
    version: String,
    /// The file of the program that answers, as the system numbers it. Two builds of one
    /// version can read the store differently, as a branch's and the one installed: an
    /// answer is taken only from the very program that asks, which on a Mac is `pacerd`
    /// behind its link `pacer`, and on Linux the one program for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    program: Option<(u64, u64)>,
    /// The file of its store, as the system numbers it: another than the one in the
    /// folder of who asks is another store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<(u64, u64)>,
    /// The moment it is about, in milliseconds.
    at: i64,
    /// What moves with every change to what the limits and logins are read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limits: Option<LimitsSaid>,
    /// Of the session that was asked about, if anything is known of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<SessionSaid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_login: Option<DefaultSaid>,
    /// The login of the folder that was asked about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    complaint: Option<String>,
    /// The file that paused sessions wait on, while the daemon keeps it as it should be
    /// (`core/docs/gate.md`, "A wait with no process"): a pause hands it on, as it does
    /// where the store was read beside that daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    room_file: Option<String>,
    /// The folders whose work waits for spare capacity on another login, where somebody named
    /// any (`core/docs/gate.md`, H1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spare: Option<SpareSaid>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpareSaid {
    folders: Vec<String>,
    /// Where the session that was asked about began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    began_in: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct LimitsSaid {
    windows: Vec<WindowSaid>,
    logins: Vec<LoginSaid>,
}

/// [`Window`], field by field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowSaid {
    account: String,
    id: String,
    label: String,
    counts: CountsSaid,
    percent: f64,
    low_by: f64,
    refusing: bool,
    resets_in: Option<i64>,
    length_ms: i64,
    half_hour: Option<f64>,
    ten_minutes: Option<f64>,
    read_ago: Option<i64>,
    read_every: i64,
    read_for: Option<i64>,
    live: Option<LiveSaid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum CountsSaid {
    Everything,
    Models(Vec<String>),
    SomeModel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LiveSaid {
    reading: f64,
    estimate: Option<f64>,
    basis: Option<String>,
    age: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LoginSaid {
    account: String,
    plan: String,
    active: bool,
    sessions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionSaid {
    account: Option<String>,
    since: Option<i64>,
    models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    own_model: Option<String>,
    may_still_bill: Vec<String>,
    may_still_bill_since: Option<i64>,
    before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refused: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct DefaultSaid {
    account: String,
    changed: i64,
}

impl From<&Window> for WindowSaid {
    fn from(window: &Window) -> Self {
        Self {
            account: window.account.clone(),
            id: window.id.clone(),
            label: window.label.clone(),
            counts: match &window.counts {
                Counts::Everything => CountsSaid::Everything,
                Counts::Models(models) => CountsSaid::Models(models.clone()),
                Counts::SomeModel => CountsSaid::SomeModel,
            },
            percent: window.percent,
            low_by: window.low_by,
            refusing: window.refusing,
            resets_in: window.resets_in,
            length_ms: window.length_ms,
            half_hour: window.half_hour,
            ten_minutes: window.ten_minutes,
            read_ago: window.read_ago,
            read_every: window.read_every,
            read_for: window.read_for,
            live: window.live.as_ref().map(|live| LiveSaid {
                reading: live.reading,
                estimate: live.estimate,
                basis: live.basis.clone(),
                age: live.age,
            }),
        }
    }
}

impl From<WindowSaid> for Window {
    fn from(said: WindowSaid) -> Self {
        Self {
            account: said.account,
            id: said.id,
            label: said.label,
            counts: match said.counts {
                CountsSaid::Everything => Counts::Everything,
                CountsSaid::Models(models) => Counts::Models(models),
                CountsSaid::SomeModel => Counts::SomeModel,
            },
            percent: said.percent,
            low_by: said.low_by,
            refusing: said.refusing,
            resets_in: said.resets_in,
            length_ms: said.length_ms,
            half_hour: said.half_hour,
            ten_minutes: said.ten_minutes,
            read_ago: said.read_ago,
            read_every: said.read_every,
            read_for: said.read_for,
            live: said.live.map(|live| Live {
                reading: live.reading,
                estimate: live.estimate,
                basis: live.basis,
                age: live.age,
            }),
        }
    }
}

impl From<&Limits> for LimitsSaid {
    fn from(limits: &Limits) -> Self {
        let login = |login: &Login| LoginSaid {
            account: login.account.clone(),
            plan: login.plan.clone(),
            active: login.active,
            sessions: login.sessions,
        };
        Self {
            windows: limits.windows.iter().map(Into::into).collect(),
            logins: limits.logins.iter().map(login).collect(),
        }
    }
}

impl From<LimitsSaid> for Limits {
    fn from(said: LimitsSaid) -> Self {
        let login = |login: LoginSaid| Login {
            account: login.account,
            plan: login.plan,
            active: login.active,
            sessions: login.sessions,
        };
        Self {
            windows: said.windows.into_iter().map(Into::into).collect(),
            logins: said.logins.into_iter().map(login).collect(),
        }
    }
}

impl From<Session> for SessionSaid {
    fn from(session: Session) -> Self {
        Self {
            account: session.account,
            since: session.since.map(|UtcMs(since)| since),
            models: session.models,
            last_model: session.last_model,
            own_model: session.own_model,
            may_still_bill: session.may_still_bill,
            may_still_bill_since: session.may_still_bill_since.map(|UtcMs(since)| since),
            before: session.before,
            refused: session.refused.map(|UtcMs(at)| at),
        }
    }
}

impl From<SessionSaid> for Session {
    fn from(said: SessionSaid) -> Self {
        Self {
            account: said.account,
            since: said.since.map(UtcMs),
            models: said.models,
            last_model: said.last_model,
            own_model: said.own_model,
            may_still_bill: said.may_still_bill,
            may_still_bill_since: said.may_still_bill_since.map(UtcMs),
            before: said.before,
            refused: said.refused.map(UtcMs),
        }
    }
}

impl DefaultSaid {
    fn of(login: DefaultLogin) -> Self {
        Self {
            account: login.account,
            changed: login.changed.0,
        }
    }

    fn login(&self) -> DefaultLogin {
        DefaultLogin {
            account: self.account.clone(),
            changed: UtcMs(self.changed),
        }
    }
}

impl From<SpareSaid> for SpareFolders {
    fn from(said: SpareSaid) -> Self {
        Self {
            folders: said.folders,
            began_in: said.began_in,
            by_file: false,
        }
    }
}

/// The folders whose work waits for spare capacity, as the store has them, and where the
/// session `id` of `agent` began, where there are any.
pub fn spare_folders(
    store: &dyn Store,
    agent: &ProviderId,
    id: Option<&str>,
) -> StoreResult<SpareFolders> {
    let said = holds(store, &SettingName::SpareFolders)?;
    let named = said.and_then(|value| settings::SpareFolders::read(&value).ok());
    let folders = named.unwrap_or_default().folders;
    let id = id.filter(|_| !folders.is_empty()).map(SessionId::new);
    let began_in = match id {
        Some(id) => began_in(store, agent, &id)?,
        None => None,
    };
    Ok(SpareFolders {
        folders,
        began_in,
        by_file: false,
    })
}

/// The file of the store in `data`, as the system numbers it.
fn file_in(data: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let about = std::fs::metadata(data.join("store.sqlite")).ok()?;
        Some((about.dev(), about.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = data;
        None
    }
}

/// The file of this program, as the system numbers it ([`Said::program`]).
pub(super) fn this_program() -> Option<(u64, u64)> {
    Program::running().ok().map(|program| program.file())
}

/// Whether a daemon is asked at all: a test can have the store read beside one.
pub(super) fn may_ask() -> bool {
    trial("LOOK").as_deref() != Some("off")
}

/// The file of the program that the daemon in `data` runs, whichever build that is
/// ([`Said::program`]): what a wait goes on as after an update. An older program asks this of a
/// newer one, so the question and these two fields stay as they are (`core/docs/api.md`).
pub(super) fn program_in(data: &Path) -> Option<(u64, u64)> {
    #[derive(Deserialize)]
    struct Runs {
        program: Option<(u64, u64)>,
        file: Option<(u64, u64)>,
    }
    if !data.join(SOCKET).exists() {
        return None;
    }
    let said = pacer_client::look(data, &format!("only={MARK}"), patience())?;
    let Runs { program, file } = serde_json::from_str(&said).ok()?;
    program.filter(|_| file.is_some() && file == file_in(data))
}

/// The daemon's side: answers each look from the store that it has open.
pub struct Answerer {
    store: Arc<SqliteStore>,
    inbox: Arc<Inbox>,
    agent: ProviderId,
    file: Option<(u64, u64)>,
    program: Option<(u64, u64)>,
    /// Whose the limits are, as it was last read: most of the work of a look, and the same
    /// for everybody who asks about one moment while nothing was stored.
    kept: Mutex<Option<Kept>>,
    /// What the last look for some who waited said to all of them, and their number
    /// (`Looks::answer`).
    same: Mutex<Option<(u64, Same)>>,
}

struct Kept {
    /// The command that asked ([`FromDaemon::by`]).
    by: String,
    of: UtcMs,
    revision: Revision,
    waiting: Vec<Fact>,
    owners: Arc<Owners>,
}

/// What a look says to everybody whom the daemon answers together: every limit, who is signed
/// in where, and the mark that was read before any of it. News of a limit comes to all who
/// wait for it at once, one in every session, and the daemon answers them one after the other
/// about one instant (`pacer_daemon::looks`): worked out for each, it was thirty times the
/// same hundreds of questions to the store. What is each one's own is its session, and that
/// is asked for each.
///
/// Whatever is stored after it was read is news past its mark, which who is told this mark
/// hears of when it asks again: nothing is lost by an answer that another got first. Nobody
/// else is told it: a look that a command asks for by itself is read for that command.
///
/// Who waited and is due [`A_LITTLE_LATER_MS`] after that at the most, while the mark stays,
/// is told the same about the same instant, as if its answer had been that long on its way.
/// News in two parts, as a reading and then whose it is, answers everybody twice, and who
/// asks again after the second part is due by itself: thirty looks more, one after the other.
struct Same {
    at: UtcMs,
    mark: Option<String>,
    complaint: Option<String>,
    /// Whose the limits are, as the limits here were read with.
    owners: Arc<Owners>,
    waiting: Vec<Fact>,
    default_login: Option<DefaultSaid>,
    /// The login of each folder that anybody asked about.
    profiles: Vec<(String, Option<String>)>,
    /// For each login that a switcher was said to be going to, as far as anybody asked.
    limits: Vec<(Option<String>, LimitsSaid)>,
}

/// See [`Same`]. A command takes an answer for its look when it is about a moment less than
/// a second before ([`is_one_moment`]): a quarter of that.
const A_LITTLE_LATER_MS: i64 = 250;

impl Answerer {
    /// `None` where a test asks for a daemon without it, as an older one is.
    pub fn new(store: Arc<SqliteStore>, inbox: Arc<Inbox>, agent: ProviderId) -> Option<Self> {
        let answerer = Self {
            // Not what lies at the path now: something else may since it was opened.
            file: store.opened().filter(|_| cfg!(unix)),
            program: this_program(),
            store,
            inbox,
            agent,
            kept: Mutex::new(None),
            same: Mutex::new(None),
        };
        trial("NO_LOOK").is_none().then_some(answerer)
    }

    /// For one moment, a second, as the command that asked, `by`, keeps it between its
    /// questions where it reads the store: while nothing was stored, and the same waits to
    /// be. Not for another command, which would read it for a moment of its own: one a
    /// moment later, past a reset or a reading that was stored for then, was told of the
    /// moment before.
    fn owners(
        &self,
        store: &dyn Store,
        links: &[AccountLink],
        waiting: &[Fact],
        now: UtcMs,
        by: Option<&str>,
    ) -> StoreResult<Arc<Owners>> {
        // Before it is read: what is stored meanwhile makes the next one read again.
        let revision = store.revision()?;
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let is_it = |kept: &&Kept| {
            let is_theirs = by == Some(kept.by.as_str());
            let is_same = kept.revision == revision && kept.waiting == waiting;
            is_theirs && is_same && is_one_moment(kept.of, now)
        };
        if let Some(kept) = kept.as_ref().filter(is_it) {
            return Ok(Arc::clone(&kept.owners));
        }
        let owners = Owners::read_with(store, links, waiting, &self.agent, now)?;
        let owners = Arc::new(owners);
        if let Some(by) = by {
            *kept = Some(Kept {
                by: by.to_owned(),
                of: now,
                revision,
                waiting: waiting.to_vec(),
                owners: Arc::clone(&owners),
            });
        }
        Ok(owners)
    }

    /// Who is signed in where, and nothing of the limits.
    fn logins(
        &self,
        answers: &Answers<'_>,
        given: &dyn Fn(&str) -> Option<String>,
        said: &mut Said,
    ) -> StoreResult<()> {
        let (store, now) = (answers.store, answers.now);
        let here = store.id();
        // Who asks for the logins alone has not looked at what waits, unless it says so.
        let waiting = match given("with") {
            Some(_) => waiting_in(&self.inbox, true, None).0,
            None => vec![],
        };
        let links = answers.keep.links(store)?;
        let logins = Owners::of_logins(&links, &waiting, &self.agent, now);
        said.default_login = logins.default_login(here).map(DefaultSaid::of);
        said.profile = given("folder").and_then(|folder| logins.of_folder(here, &folder));
        Ok(())
    }

    /// For the session that asks, as of now: read for each, also of those that are told the
    /// same of the limits.
    fn spare(
        &self,
        store: &dyn Store,
        given: &dyn Fn(&str) -> Option<String>,
    ) -> StoreResult<Option<SpareSaid>> {
        let found = spare_folders(store, &self.agent, given("session").as_deref())?;
        Ok((!found.folders.is_empty()).then_some(SpareSaid {
            folders: found.folders,
            began_in: found.began_in,
        }))
    }

    fn look(
        &self,
        answers: &Answers<'_>,
        given: &dyn Fn(&str) -> Option<String>,
        together: Option<u64>,
        said: &mut Said,
    ) -> StoreResult<()> {
        let (store, now) = (answers.store, answers.now);
        let here = store.id();
        let logins_with = |waiting: &[Fact], at: UtcMs| -> StoreResult<Owners> {
            let links = answers.keep.links(store)?;
            Ok(Owners::of_logins(&links, waiting, &self.agent, at))
        };
        let read = |mark: Option<Option<String>>, by: Option<&str>| -> StoreResult<Same> {
            // Before reading, so that what comes meanwhile is news.
            let mark = mark.unwrap_or_else(|| self.mark(now));
            let (waiting, complaint) = waiting_in(&self.inbox, true, None);
            let links = answers.keep.links(store)?;
            let logins = Owners::of_logins(&links, &waiting, &self.agent, now);
            let owners = self.owners(store, &links, &waiting, now, by)?;
            Ok(Same {
                at: now,
                mark,
                complaint,
                owners,
                default_login: logins.default_login(here).map(DefaultSaid::of),
                profiles: vec![],
                limits: vec![],
                waiting,
            })
        };
        // Answers come one after the other (`Hub::in_turn_at`), so nobody waits here.
        let mut last = self.same.lock().unwrap_or_else(PoisonError::into_inner);
        let mut alone = None;
        let same = match together {
            // Read for this one, and kept for nobody.
            None => alone.insert(read(None, given("by").as_deref())?),
            Some(together) => {
                let mut mark = None;
                let known = match last.take() {
                    Some((with, known)) if with == together && known.at == now => Some(known),
                    // Read for others, a little before, and nothing stored since.
                    Some((_, known)) => {
                        mark = Some(self.mark(now));
                        let is_soon = (0..A_LITTLE_LATER_MS).contains(&(now.0 - known.at.0));
                        let stays = known.mark.is_some() && Some(&known.mark) == mark.as_ref();
                        (is_soon && stays).then_some(known)
                    }
                    None => None,
                };
                // Theirs, and none of them is the command that asked before.
                let same = match known {
                    Some(known) => known,
                    None => read(mark, None)?,
                };
                &mut last.insert((together, same)).1
            }
        };
        // The moment that all of it is about.
        let now = same.at;
        said.at = now.0;
        said.mark.clone_from(&same.mark);
        said.complaint.clone_from(&same.complaint);
        said.default_login.clone_from(&same.default_login);
        if let Some(folder) = given("folder") {
            let known = same.profiles.iter().find(|(of, _)| *of == folder);
            said.profile = match known {
                Some((_, login)) => login.clone(),
                None => {
                    let login = logins_with(&same.waiting, now)?.of_folder(here, &folder);
                    same.profiles.push((folder, login.clone()));
                    login
                }
            };
        }
        let switched_to = given("switched");
        let asked = Asked {
            views: store,
            agent: &self.agent,
            marks: &pacer_source_claude::helper_marks(),
            here,
            now,
            switched_to: switched_to.as_deref(),
            owners: &same.owners,
            began: None,
            has_own: false,
        };
        let known = same.limits.iter().find(|(to, _)| *to == switched_to);
        let limits = match known {
            Some((_, limits)) => limits.clone(),
            None => {
                let mut limits = asked.limits()?;
                // What the daemon knows and the store does not: when a limit that did not
                // move was read last, and what it estimates since.
                let told = serde_json::to_value(answers.all_limits()?);
                let last_read = told.map_or(vec![], |told| each_read(&told));
                for window in &mut limits.windows {
                    look_again(window, &last_read, now);
                }
                let limits = LimitsSaid::from(&limits);
                same.limits.push((switched_to.clone(), limits.clone()));
                limits
            }
        };
        said.limits = Some(limits);
        if let Some(id) = given("session") {
            let at = given("began").and_then(|at| at.parse().ok()).map(UtcMs);
            let at = at.filter(|at| (UtcMs(0)..=now).contains(at));
            // Who says when it began has a login of its own, and says nothing of whose.
            let began = at.map(|at| Began { at, login: None });
            let began = began.as_ref();
            // The folder is told only where it is not the machine's ordinary one.
            let has_own = given("own").is_some() || given("folder").is_some();
            let asked = Asked {
                began,
                has_own,
                ..asked
            };
            let session = asked.session(&id)?;
            said.session = session.map(Into::into);
        }
        Ok(())
    }
}

impl Looks for Answerer {
    fn mark(&self, now: UtcMs) -> Option<String> {
        let mark = self.store.limits_mark(now).ok()?;
        Some(mark.to_string())
    }

    fn answer(
        &self,
        answers: &Answers<'_>,
        asked: &[(String, String)],
        together: Option<u64>,
        beside: &Beside,
    ) -> StoreResult<String> {
        let given = |name: &str| {
            let found = asked.iter().rev().find(|(known, _)| known == name);
            found.map(|(_, value)| value.clone())
        };
        let only = given("only");
        let mut said = Said {
            version: VERSION.to_owned(),
            program: self.program,
            file: self.file,
            at: answers.now.0,
            ..Said::default()
        };
        match only.as_deref() {
            Some(MARK) => said.mark = self.mark(answers.now),
            // Who asks for the logins alone waits for no news, and is told no mark.
            Some(LOGINS) => {
                self.logins(answers, &given, &mut said)?;
                said.spare = self.spare(answers.store, &given)?;
            }
            _ => {
                self.look(answers, &given, together, &mut said)?;
                said.spare = self.spare(answers.store, &given)?;
                // As it is now, whoever was answered with the same before.
                said.room_file.clone_from(&beside.room_file);
            }
        }
        // Nothing in it that cannot be written. Who gets nothing reads the store itself.
        Ok(serde_json::to_string(&said).unwrap_or_default())
    }
}

/// What a command asks about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    Limits,
    Logins,
    Mark,
}

/// The command's side: asks the daemon, and opens no store.
/// How a command asks the daemon for a look.
#[derive(Clone, Copy)]
pub enum Asks<'a> {
    /// At its socket, as a program of its own.
    AtTheSocket,
    /// In the daemon, which runs this command for the small program that handed it on: it
    /// answers as at its socket, at once (`/v1/run`).
    Here(&'a Look<'a>),
}

pub struct FromDaemon<'a> {
    clock: Arc<dyn Clock>,
    asks: Asks<'a>,
    env: Env,
    data: PathBuf,
    /// [`Said::program`] of this one: an answer is taken only from a daemon of the same file.
    program: Option<(u64, u64)>,
    /// Which command asks: the process, and when it began to ask.
    by: String,
    /// Where the ordinary login is, `~/.claude`.
    ordinary: PathBuf,
    /// The answer to the last look, for the questions of one moment.
    last: Option<Said>,
    /// What came with the news that a rest waited for: the next look, if it is soon, and the
    /// login that a switcher's heartbeat said when it was asked for ([`Self::switched`]).
    early: Option<(Said, Option<String>)>,
    /// A look at the limits was answered: what waits to be stored counts from then on, for
    /// the logins too.
    looked: bool,
    /// The mark at the last look.
    seen: Option<String>,
    complaint: Option<String>,
    /// [`Said::room_file`] of the last look.
    room_file: Option<String>,
}

impl<'a> FromDaemon<'a> {
    /// `None` for who has to read the store itself: a program that began with a login it
    /// does not say is its own, whose login only the store and the keychain tell.
    pub fn new(
        clock: Arc<dyn Clock>,
        env: Env,
        data: PathBuf,
        home: &Path,
        asks: Asks<'a>,
    ) -> Option<Self> {
        let asks_whose = env.get("PACE_BEGAN").is_some() && env.get("PACE_OWN_LOGIN").is_none();
        if asks_whose || !may_ask() {
            return None;
        }
        let by = format!("{}-{}", super::process_id(), clock.now().0);
        Some(Self {
            clock,
            asks,
            env,
            data,
            program: this_program(),
            by,
            ordinary: home.join(".claude"),
            last: None,
            early: None,
            looked: false,
            seen: None,
            complaint: None,
            room_file: None,
        })
    }

    /// The folder to ask the login of: where this session's login is, unless that is the
    /// ordinary place.
    fn folder(&self) -> Option<&str> {
        let folder = self.env.get("CLAUDE_CONFIG_DIR")?.trim_end_matches('/');
        (Path::new(folder) != self.ordinary).then_some(folder)
    }

    /// The login that a switcher's heartbeat says the machine is going to, at `now`: none
    /// where there is no switcher, or what it wrote is old.
    fn switched(&self, now: UtcMs) -> Option<String> {
        rotation::read(&self.env, now).map(|beat| beat.active)
    }

    /// `switched` is what [`Self::switched`] says, for a look at the limits.
    fn question(&self, what: What, now: Option<UtcMs>, switched: Option<&str>) -> String {
        let pair = pacer_client::pair;
        let mut asked = vec![];
        if let Some(UtcMs(now)) = now {
            asked.push(format!("now={now}"));
        }
        match what {
            What::Mark => asked.push(format!("only={MARK}")),
            What::Logins => {
                asked.push(format!("only={LOGINS}"));
                if self.looked {
                    asked.push("with=waiting".to_owned());
                }
                if let Some(id) = self.env.get("CLAUDE_CODE_SESSION_ID") {
                    asked.push(pair("session", id));
                }
            }
            What::Limits => {
                asked.push(pair("by", &self.by));
                if let Some(id) = self.env.get("CLAUDE_CODE_SESSION_ID") {
                    asked.push(pair("session", id));
                }
                if let Some(began) = self.env.get("PACE_BEGAN") {
                    asked.push(pair("began", began));
                }
                if self.env.get("PACE_OWN_LOGIN").is_some() {
                    asked.push("own=1".to_owned());
                }
                if let Some(switched) = switched {
                    asked.push(pair("switched", switched));
                }
            }
        }
        if let Some(folder) = self.folder().filter(|_| what != What::Mark) {
            asked.push(pair("folder", folder));
        }
        asked.join("&")
    }

    /// What the daemon of this very program that keeps the store here says, if one does.
    /// Where there is no socket nobody is asked.
    fn asked(&self, question: &str, patience: Duration) -> Option<Said> {
        let answer = match self.asks {
            Asks::Here(look) => look(question, patience)?,
            Asks::AtTheSocket if !self.data.join(SOCKET).exists() => return None,
            Asks::AtTheSocket => pacer_client::look(&self.data, question, patience)?,
        };
        let said: Said = serde_json::from_str(&answer).ok()?;
        // Every build says the same version, and the version said nothing.
        let is_ours = said.program.is_some() && said.program == self.program;
        let is_here = said.file.is_some() && said.file == file_in(&self.data);
        (is_ours && is_here).then_some(said)
    }

    fn take(&mut self, said: Said, what: What) {
        if what == What::Limits {
            self.looked = true;
            self.seen.clone_from(&said.mark);
            self.complaint = self.complaint.take().or_else(|| said.complaint.clone());
            self.room_file.clone_from(&said.room_file);
        }
        self.last = Some(said);
    }

    fn ask(&mut self, what: What, now: UtcMs) -> Option<&Said> {
        let switched = (what == What::Limits).then(|| self.switched(now)).flatten();
        let question = self.question(what, Some(now), switched.as_deref());
        let said = self.asked(&question, patience())?;
        self.take(said, what);
        self.last.as_ref()
    }

    /// The answer of this moment, if there is one that has `what`.
    fn of_this_moment(&self, what: What, now: UtcMs) -> Option<&Said> {
        let said = self.last.as_ref()?;
        let has_it = what != What::Limits || said.limits.is_some();
        (has_it && is_one_moment(UtcMs(said.at), now)).then_some(said)
    }

    /// `None` wherever no daemon answers: then the store is read.
    pub fn limits(&mut self, now: UtcMs) -> Option<Limits> {
        let early = self.early.take();
        // Asked for when the rest began, which can be minutes before: where a switcher has
        // moved the machine to another login since, or stopped saying where, it is a look for
        // the login of then.
        let early = early.filter(|(said, switched)| {
            let is_soon = said.limits.is_some() && is_one_moment(UtcMs(said.at), now);
            is_soon && *switched == self.switched(now)
        });
        match early {
            Some((said, _)) => self.take(said, What::Limits),
            None => {
                self.ask(What::Limits, now)?;
            }
        }
        let limits = self.last.as_ref()?.limits.clone()?;
        Some(limits.into())
    }

    pub fn session(&mut self, id: &str, now: UtcMs) -> Option<Option<Session>> {
        if self.env.get("CLAUDE_CODE_SESSION_ID") != Some(id) {
            return None;
        }
        if self.of_this_moment(What::Limits, now).is_none() {
            self.ask(What::Limits, now)?;
        }
        let said = self.last.as_ref()?;
        Some(said.session.clone().map(Into::into))
    }

    pub fn default_login(&mut self, now: UtcMs) -> Option<Option<DefaultLogin>> {
        if self.of_this_moment(What::Logins, now).is_none() {
            self.ask(What::Logins, now)?;
        }
        let said = self.last.as_ref()?;
        Some(said.default_login.as_ref().map(DefaultSaid::login))
    }

    /// With whatever was answered last: every answer has them, so a look asks for nothing more.
    pub fn spare_folders(&mut self, id: Option<&str>, now: UtcMs) -> Option<SpareFolders> {
        if self.env.get("CLAUDE_CODE_SESSION_ID") != id {
            return None;
        }
        if self.last.is_none() {
            self.ask(What::Logins, now)?;
        }
        let said = self.last.as_ref()?.spare.clone();
        Some(said.map(Into::into).unwrap_or_default())
    }

    pub fn profile(&mut self, folder: &str) -> Option<Option<String>> {
        let now = self.clock.now();
        let folder = folder.trim_end_matches('/');
        // Named or not, it is where the ordinary login is.
        if Path::new(folder) == self.ordinary {
            let login = self.default_login(now)?;
            return Some(login.map(|login| login.account));
        }
        if self.folder() != Some(folder) {
            return None;
        }
        if self.of_this_moment(What::Logins, now).is_none() {
            self.ask(What::Logins, now)?;
        }
        Some(self.last.as_ref()?.profile.clone())
    }

    /// Whether there may be more to know than at the last look. `None` without a daemon.
    pub fn has_news(&mut self) -> Option<bool> {
        let asked = self.question(What::Mark, Some(self.clock.now()), None);
        let said = self.asked(&asked, patience())?;
        Some(said.mark != self.seen)
    }

    /// The mark at the last look that it answered, as the store has it too
    /// ([`SqliteStore::limits_mark`]).
    pub fn seen(&self) -> Option<&str> {
        self.seen.as_deref()
    }

    /// Waits for news, `most` milliseconds at the longest, on the daemon's word: asleep
    /// until it answers. `None` where it cannot, without having waited.
    pub fn news_within(&mut self, most: i64) -> Option<bool> {
        let seen = self.seen.clone()?;
        // So that it answers before this stops listening: who rests longer asks again then.
        let longest = held().saturating_sub(PAST).as_millis();
        let most = most.clamp(1, i64::try_from(longest).unwrap_or(i64::MAX).max(1));
        let pair = pacer_client::pair;
        let switched = self.switched(self.clock.now());
        let asked = [
            pair("since", &seen),
            format!("for={most}"),
            self.question(What::Limits, None, switched.as_deref()),
        ];
        let patience = Duration::from_millis(most.unsigned_abs()) + PAST;
        let Some(said) = self.asked(&asked.join("&"), patience) else {
            // Gone, or another one: the next look finds out, and it is now.
            self.seen = None;
            return Some(true);
        };
        let is_news = said.mark.as_deref() != Some(seen.as_str());
        // As on a machine too busy to hand the answer over at once, for a test: it is taken
        // for the next look only while it is less than a second old ([`Self::limits`]).
        let late = trial("LOOK_TAKEN_AFTER_MS").and_then(|ms| ms.parse().ok());
        if let Some(late) = late {
            self.clock.sleep(Duration::from_millis(late));
        }
        // It is the look that follows, too.
        self.early = Some((said, switched));
        Some(is_news)
    }

    /// Nothing is asked for a while.
    pub fn let_go(&mut self) {
        self.last = None;
    }

    pub fn complaint(&mut self) -> Option<String> {
        self.complaint.take()
    }

    /// Where the daemon that answered the last look keeps the file that paused sessions wait
    /// on, if it keeps it as it should be.
    pub fn room_file(&self) -> Option<String> {
        self.room_file.clone()
    }

    /// Where what Claude Code tells of the limits is left for Pacer.
    pub fn inbox(&self) -> PathBuf {
        self.data.join(INBOX)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use pacer_ports::testing::ManualClock;

    use super::*;
    use crate::gate::words::stamp;

    /// 2026-03-07 12:00 UTC.
    const NOW: i64 = 1_772_884_800_000;

    /// A folder of its own, gone with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("pacer-look-{}-{name}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A daemon says which store it answers for, and that is the one it opened: one put at its
    /// path since is another, and a command that opens that one reads it.
    #[test]
    fn a_daemon_answers_for_the_store_it_opened() {
        let folder = Folder::new("opened");
        let store = Arc::new(SqliteStore::open(&folder.0).unwrap());
        let opened = file_in(&folder.0);
        assert!(opened.is_some() || cfg!(not(unix)));
        let path = folder.0.join("store.sqlite");
        fs::rename(&path, folder.0.join("moved.sqlite")).unwrap();
        fs::write(&path, b"").unwrap();
        assert_ne!(file_in(&folder.0), opened);
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let inbox = Inbox::new(folder.0.clone(), store.id().clone(), clock);
        let agent = ProviderId::new("agent-a");
        let answerer = Answerer::new(store, Arc::new(inbox), agent).unwrap();
        assert_eq!(answerer.file, opened);
    }

    /// Whose the limits are is worked out for the moment a command asks about, and kept for
    /// the questions that command asks next, as it keeps it for itself where it reads the
    /// store. Another command, a moment later, is told of its own moment: a reading or a
    /// reset in between is in what it is told, as in what it would read itself.
    #[test]
    fn whose_the_limits_are_is_kept_for_the_command_that_asked() {
        let folder = Folder::new("owners");
        let store = Arc::new(SqliteStore::open(&folder.0).unwrap());
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let inbox = Inbox::new(folder.0.clone(), store.id().clone(), clock);
        let agent = ProviderId::new("agent-a");
        let answerer = Answerer::new(Arc::clone(&store), Arc::new(inbox), agent).unwrap();
        let owners = |by: Option<&str>, at: i64| {
            answerer
                .owners(store.as_ref(), &[], &[], UtcMs(at), by)
                .unwrap()
        };
        let first = owners(Some("1-a"), NOW);
        assert!(
            Arc::ptr_eq(&first, &owners(Some("1-a"), NOW + 400)),
            "not kept"
        );
        assert!(
            !Arc::ptr_eq(&first, &owners(Some("2-b"), NOW + 500)),
            "another's"
        );
        // Nor for anybody who does not say who asks, as all who are answered together.
        let theirs = owners(None, NOW + 600);
        assert!(!Arc::ptr_eq(&theirs, &owners(None, NOW + 600)));
    }

    /// What a switcher writes: the login it has the machine on, at `at`.
    fn beat(path: &Path, active: &str, at: i64) {
        let beat = serde_json::json!({ "updatedAt": stamp(UtcMs(at)), "active": active });
        fs::write(path, beat.to_string()).unwrap();
    }

    /// A wait asks for the news after its look when its rest begins, with the login that a
    /// switcher said then, and the answer can come minutes later. Taken for its next look after
    /// the switcher moved the machine to another login, a session whose login nobody knows
    /// was judged by the login it left: GO where the new one is full. Then it asks again, of
    /// the login of now. (Nothing answers here, so that a look not taken is none at all.)
    #[test]
    fn an_answer_asked_for_before_the_switcher_moved_is_not_the_next_look() {
        let folder = Folder::new("switched");
        let rotation = folder.0.join("rotation.json");
        let env: Env = [("PACE_ROTATION".to_owned(), rotation.display().to_string())]
            .into_iter()
            .collect();
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let data = folder.0.join("data");
        let mut daemon = FromDaemon::new(clock, env, data, &folder.0, Asks::AtTheSocket).unwrap();
        let said = Said {
            at: NOW,
            limits: Some(LimitsSaid::default()),
            ..Said::default()
        };
        let mut early = |switched: Option<&str>| {
            daemon.early = Some((said.clone(), switched.map(str::to_owned)));
            daemon.limits(UtcMs(NOW)).is_some()
        };

        beat(&rotation, "acme", NOW);
        assert!(early(Some("acme")), "the switcher said the same");
        assert!(!early(Some("globex")), "it moved to another login since");
        assert!(!early(None), "it began to say where");
        // What it said is too old to count now.
        beat(&rotation, "acme", NOW - 60 * 60_000);
        assert!(!early(Some("acme")), "it stopped saying where");
        assert!(early(None), "nobody said anything, then or now");
    }
}
