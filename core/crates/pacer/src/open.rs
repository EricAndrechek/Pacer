//! The one place that says which store, which agents and which system Pacer runs
//! with.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use pacer_api::{About, WindowName, WindowNames, source_name};
use pacer_daemon::answers::Answers;
use pacer_daemon::{Keep, LimitsOnline};
use pacer_domain::Switcher;
use pacer_domain::settings::{DesktopFolders, SettingName, SettingValue};
use pacer_engine::{Engine, Freshness, NEVER, News, Rules, State, Work, holds, logins_left};
use pacer_platform_native::files::user;
use pacer_platform_native::git::GitFolders;
use pacer_platform_native::{Locations, SystemClock, ThisHost, Unclear};
use pacer_ports::{
    Clock, Ledger, Provider, Rederive, Store, StoreError, StoreResult, UsageSource, Views, Wake,
    WriterRole,
};
use pacer_source_claude::{API_WINDOWS, Inbox, Places, Telemetry, Transcripts};
use pacer_store_sqlite::{SCHEMA, SqliteStore};
use serde_json::Value;

use crate::progress::Shown;
use crate::usage::zone;
use crate::{Failure, prices, reports, settings_file};

/// Where the plugin and the statusline step leave readings (`core/docs/inbox.md`).
pub const INBOX: &str = "inbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A number that is larger in a later build: the app's script has one compiled in, as several
/// of the app's versions can have one of this program's.
pub fn build() -> Option<u64> {
    let tried = trial("BUILD");
    let built = tried.as_deref().or(option_env!("PACER_BUILD"));
    built?.parse().ok()
}

/// What a test says with `PACER_TEST_…`. Never in a build that anybody gets: there the code
/// for it is missing.
pub fn trial(name: &str) -> Option<String> {
    let is_one = cfg!(any(debug_assertions, pacer_trial));
    let value = is_one.then(|| std::env::var(format!("PACER_TEST_{name}")))?;
    value.ok()
}

/// While a daemon reads a long history for the first time, a command that wants all of
/// it would wait for minutes. It says that some is missing instead.
const PATIENCE_WITH_DAEMON: Duration = Duration::from_secs(2);

/// To store what another Pacer kept somebody waits this many times this long for whoever
/// writes.
const TRIES: u32 = 100;
const BETWEEN: Duration = Duration::from_millis(100);
/// For whoever writes at this moment, before a setting is stored.
const PATIENCE_TO_SET: Duration = Duration::from_secs(10);

/// What setup kept of the shell that it ran in the last time ([`also`]).
static KEPT: OnceLock<Vec<(&str, String)>> = OnceLock::new();

/// From now on these count as if they were set, unless they are. For setup, which works
/// where its service does also from a shell that says nothing of it. Only the first call
/// does anything.
pub fn also(kept: Vec<(&'static str, String)>) {
    let _ = KEPT.set(kept);
}

/// A variable that says where something is.
fn variable(name: &str) -> Option<OsString> {
    let kept = || {
        let mut kept = KEPT.get()?.iter();
        let (_, value) = kept.find(|(kept, _)| *kept == name)?;
        Some(OsString::from(value))
    };
    std::env::var_os(name).or_else(kept)
}

pub fn locations() -> Result<Locations, Failure> {
    let places = find_places()?;
    root_in_the_home_of_another(&places)?;
    Ok(places)
}

/// Every command that can write: what root writes in somebody's home they could not change
/// or delete, and a folder of root's there keeps their own Pacer out from then on. However
/// root came there: a container that has a home folder from outside does the same to it.
/// Where root has a folder already there is nothing to break, and whoever names one means it.
/// The gate asks before it writes its own state, which is in that home too.
pub fn root_in_the_home_of_another(places: &Locations) -> Result<(), Failure> {
    let owner = |path: &Path| fs::metadata(path).ok().map(|found| found.uid());
    let is_named = variable("PACER_DATA_DIR").is_some_and(|folder| !folder.is_empty());
    let may = is_named || may_write(owner(&places.home), owner(&places.data), user());
    if may {
        return Ok(());
    }
    Err(Failure::no_answer(format!(
        "Pacer runs as root here, and what root writes in {} its owner could not change. Run it \
         without sudo, or set PACER_DATA_DIR to a folder of root's.",
        places.home.display()
    )))
}

/// `home` and `data` are who owns them, if they are there.
fn may_write(home: Option<u32>, data: Option<u32>, user: u32) -> bool {
    let is_others = home.is_some_and(|owner| owner != 0);
    user != 0 || !is_others || data == Some(0)
}

/// What setup writes is in the home folder wherever Pacer's own folder is, so it is
/// stricter.
pub fn not_root_in_a_home_of_another(home: &Path, owner: u32, user: u32) -> Result<(), Failure> {
    if owner != user && user == 0 {
        return Err(Failure::no_answer(format!(
            "Run this without sudo: what root writes in {} its owner could not change.",
            home.display()
        )));
    }
    Ok(())
}

/// Of whoever runs this, and whether they may write there or not.
pub fn find_places() -> Result<Locations, Failure> {
    Locations::by(variable).map_err(|unclear| match unclear {
        Unclear::NoHome => {
            Failure::no_answer("Nothing says where your home folder is. Set HOME to it.")
        }
        Unclear::RelativeDataDir => Failure::misused(
            "PACER_DATA_DIR is not a whole path. Set it to one that starts with /, or unset it.",
        ),
        Unclear::RelativeConfigDir => Failure::misused(
            "PACER_CONFIG_DIR is not a whole path. Set it to one that starts with /, or unset it.",
        ),
    })
}

pub struct Pacer {
    /// Where everything of Pacer's is.
    pub data: PathBuf,
    pub store: Arc<SqliteStore>,
    pub agents: Vec<Provider>,
    /// Where what Claude Code shows of the limits is left for Pacer. One of the sources
    /// above, unless there is no such folder yet and nobody waits for it.
    pub inbox: Arc<Inbox>,
    /// The same as one of the sources above, for what only it can say.
    pub transcripts: Arc<Transcripts>,
    /// The price list and the rules that count by it, read when something is first counted
    /// or asked of them. Who only asks about limits beside a daemon never does, in every
    /// session and every few seconds: the list is a few thousand prices to read, and to keep.
    priced: OnceLock<(prices::Saved, Arc<Rules>)>,
    clock: Arc<dyn Clock>,
    folders: GitFolders,
    host: ThisHost,
}

/// What Pacer runs for, and so what it reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum For {
    Usage,
    /// Never transcripts: whoever asks about limits asks often, and while work waits.
    Limits,
    /// All of it, and what comes later.
    Daemon,
}

impl Pacer {
    pub fn for_usage() -> Result<Self, Failure> {
        Self::open(For::Usage, Arc::new(SystemClock))
    }

    pub fn for_limits(clock: Arc<dyn Clock>) -> Result<Self, Failure> {
        Self::open(For::Limits, clock)
    }

    pub fn for_daemon() -> Result<Self, Failure> {
        Self::open(For::Daemon, crate::clock::of_daemon())
    }

    fn open(what: For, clock: Arc<dyn Clock>) -> Result<Self, Failure> {
        Self::open_at(locations()?, what, clock)
    }

    /// Of a home that a test made up.
    #[cfg(test)]
    pub fn for_limits_at(here: Locations, clock: Arc<dyn Clock>) -> Result<Self, Failure> {
        Self::open_at(here, For::Limits, clock)
    }

    fn open_at(here: Locations, what: For, clock: Arc<dyn Clock>) -> Result<Self, Failure> {
        let store = SqliteStore::open(&here.data).map_err(|error| {
            reports::store_failed(&error);
            cannot_open(&error, &here.data)
        })?;
        // Nobody but that daemon may write, so nobody can bring it up to date.
        if store.was_older()
            && what != For::Daemon
            && let Some(kept) = kept_by_an_older_build(&here.data)
        {
            return Err(kept);
        }
        let folder = here.data.join(INBOX);
        // Setup makes it. Until then usage is no less complete without.
        let has_inbox = what != For::Usage || folder.is_dir();
        let store = Arc::new(store);
        let said = Arc::clone(&store);
        let inbox = Inbox::new(folder, store.id().clone(), clock.clone());
        // Where nobody can say, it is as if there had been no change.
        let inbox = Arc::new(inbox.and_left(move |now| {
            let links = said.account_links().map(|links| links.value);
            logins_left(&links.unwrap_or_default(), said.id(), now)
        }));
        let mut sources: Vec<Arc<dyn UsageSource>> = vec![];
        // First, or a daemon would know no limit until it has read a long history.
        if has_inbox {
            sources.push(inbox.clone());
        }
        let transcripts = Transcripts::new(places(&here), store.id().clone());
        let said = Arc::clone(&store);
        let transcripts = Arc::new(transcripts.and_desktops(move || desktops(said.as_ref())));
        if what != For::Limits {
            sources.push(transcripts.clone());
        }
        let claude = Provider {
            id: pacer_source_claude::provider(),
            name: "Claude Code".to_owned(),
            sources,
            pushed: vec![Arc::new(Telemetry::new(store.id().clone()))],
        };
        Ok(Self {
            data: here.data,
            store,
            agents: vec![claude],
            inbox,
            transcripts,
            priced: OnceLock::new(),
            clock,
            folders: GitFolders::default(),
            host: ThisHost::new(VERSION),
        })
    }

    /// For who must not make one by asking.
    pub fn has_store(data: &Path) -> bool {
        data.join("store.sqlite").is_file()
    }

    /// Counts by the newest prices that are here. Whoever goes on for long calls it before
    /// each time that something is taken in.
    pub fn renew_prices(&self) {
        let (prices, rules) = self.priced();
        prices.look_again(rules);
    }

    fn priced(&self) -> &(prices::Saved, Arc<Rules>) {
        self.priced.get_or_init(|| {
            let (prices, rules) = prices::Saved::read(&self.data);
            (prices, Arc::new(rules))
        })
    }

    /// What is known of the price list that is here.
    pub fn prices(&self) -> &prices::Saved {
        &self.priced().0
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine::new(
            self.store.as_ref(),
            self.rules(),
            self.clock.as_ref(),
            &self.folders,
        )
        .on(&self.host)
    }

    /// The daemon that takes in what is new, if one answers.
    pub fn daemon(&self) -> Option<About> {
        pacer_client::daemon(&self.data, VERSION, self.store.id().as_str())
    }

    /// The same, without having it store first what it heard: for who reads that where it waits.
    pub fn daemon_as_it_is(&self) -> Option<About> {
        pacer_client::daemon_as_it_is(&self.data, VERSION, self.store.id().as_str())
    }

    /// Takes in what is new, and shows on a terminal what it is waiting for. With a
    /// daemon that does this all the time there is nothing to do.
    pub fn catch_up(&self, work: &Work) -> Freshness {
        let daemon = self.daemon();
        let mut patience = work.patience;
        if let Some(daemon) = daemon {
            if is_up_to_date(&daemon, work.agents) {
                return Freshness {
                    state: State::CaughtUp,
                    sources: vec![],
                    folders_left: daemon.folders_left,
                    news: News::default(),
                };
            }
            patience = patience.min(PATIENCE_WITH_DAEMON);
        }
        let mut shown = Shown::new(self.clock.as_ref());
        let work = Work { patience, ..*work };
        self.engine()
            .catch_up(&work, &mut |progress| shown.update(progress))
    }

    /// The right to store something, with every total up to date.
    pub fn ledger(&self) -> StoreResult<Box<dyn Ledger + '_>> {
        let mut tries = 0;
        let mut ledger = loop {
            match self.store.writer(WriterRole::Command) {
                Err(StoreError::Busy(_)) if tries < TRIES => self.clock.sleep(BETWEEN),
                answer => break answer?,
            }
            tries += 1;
        };
        while ledger.rederive(self.rules(), usize::MAX)? == Rederive::More {}
        Ok(ledger)
    }

    /// What the totals follow.
    pub fn rules(&self) -> &Rules {
        &self.priced().1
    }

    /// The same, to be read by another thread.
    pub fn shared_rules(&self) -> Arc<Rules> {
        Arc::clone(&self.priced().1)
    }

    /// Sets `name`, or takes back with `None` what was said of it. A daemon does it where one
    /// runs, so that whoever shows it hears of that at once.
    pub fn set(&self, name: &SettingName, value: Option<&Value>) -> Result<(), Failure> {
        // Here first, so that it is the same sentence with a daemon and without.
        let value = value.map(|value| name.settle(value)).transpose();
        let value =
            value.map_err(|why| Failure::misused(format!("Nothing was changed: {why}.")))?;
        if self.has_own_daemon() {
            let text = value.as_ref().map(Value::to_string);
            let answer =
                pacer_client::change(&self.data, name.word(), &name.about(), text.as_deref());
            return match answer {
                Some((200, _)) => Ok(()),
                Some((_, why)) => Err(Failure::no_answer(why.trim_end())),
                None => Err(Failure::no_answer(
                    "The daemon does not say whether it changed that. Look with `pacer config`, \
                     and try again.",
                )),
            };
        }
        // What was changed in the file before counts as earlier, and this is the latest.
        settings_file::keep(self);
        let engine = self.engine();
        let role = WriterRole::Command;
        let done = engine.change(name, value.as_ref(), role, PATIENCE_TO_SET, &NEVER);
        let done = done
            .map(drop)
            .map_err(|error| Failure::no_answer(format!("Nothing was changed: {error}.")));
        settings_file::keep(self);
        done
    }

    /// Whether a daemon of this version runs for this store, which keeps the settings file
    /// and through which settings are changed. One that is only busy would not hear of what
    /// was written beside it.
    pub fn has_own_daemon(&self) -> bool {
        let daemon = pacer_client::any_daemon(&self.data);
        let is_ours = |it: About| it.version == VERSION && it.store == self.store.id().as_str();
        daemon.is_some_and(is_ours)
    }

    /// What the API says of this store, found out here.
    pub fn answers<T>(&self, ask: impl FnOnce(&Answers) -> StoreResult<T>) -> Result<T, Failure> {
        let now = self.clock.now();
        let answer = ask(&Answers {
            store: self.store.as_ref(),
            names: &window_names(),
            keep: &Keep::default(),
            zone: &zone(now),
            now,
            lag: None,
            online: &LimitsOnline::default(),
            said_again: &[],
            version: VERSION,
            // No command that asks here lists the accounts.
            switcher: &Switcher::default,
            logins: None,
        });
        answer.map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")))
    }

    /// What people call an agent.
    pub fn agent_name(&self, id: &str) -> Option<&str> {
        let agent = self.agents.iter().find(|agent| agent.id.as_str() == id);
        agent.map(|agent| agent.name.as_str())
    }
}

/// What the API calls the limits that every plan has.
pub fn window_names() -> WindowNames {
    WindowNames::new(API_WINDOWS.map(|it| WindowName {
        window: it.window,
        field: it.field,
        label: it.label,
        group: it.group,
    }))
}

/// Where Claude Code's files are.
pub fn places(here: &Locations) -> Places {
    Places {
        config_dir: variable("CLAUDE_CONFIG_DIR"),
        xdg_config_home: Some(here.config.clone().into()),
        home: here.home.clone(),
        apps: cfg!(target_os = "macos").then(|| here.home.join("Library/Application Support")),
        desktops: vec![], // a store says it, see `desktops`
    }
}

/// Where else somebody said that a Claude Desktop keeps its sessions. None where the store
/// cannot say it: what was read of them stays, and the next look asks again.
pub fn desktops(store: &dyn Store) -> Vec<PathBuf> {
    let said = holds(store, &SettingName::DesktopFolders).ok().flatten();
    let said = said.and_then(|value| DesktopFolders::read(&value).ok());
    let folders = said.unwrap_or_default().folders.into_iter();
    folders.map(PathBuf::from).collect()
}

fn is_up_to_date(daemon: &About, agents: &[Provider]) -> bool {
    let mut sources = agents.iter().flat_map(|agent| {
        let sources = agent.sources.iter();
        sources.map(|source| match source.wake() {
            Wake::Changes(folders) => Some(source_name(&agent.id, &source.id(), &folders)),
            Wake::NotYet => None,
        })
    });
    sources.all(|source| source.is_some_and(|source| daemon.up_to_date.contains(&source)))
}

/// In words for whoever typed the command, with what they can do about it.
pub fn cannot_open(error: &StoreError, folder: &Path) -> Failure {
    if pacer_store_sqlite::is_older(error)
        && let Some(kept) = kept_by_an_older_build(folder)
    {
        return kept;
    }
    let folder = folder.display();
    Failure::no_answer(match error {
        StoreError::NewerSchema { .. } => format!(
            "The store in {folder} was written by a newer Pacer. Update this one to read it."
        ),
        StoreError::TrialSchema { .. } => format!(
            "The store in {folder} is from a trial version of Pacer, which this one cannot read. \
             Move it away, and Pacer reads your history again."
        ),
        StoreError::Corrupt(what) => format!(
            "The store in {folder} cannot be used: {what}. Nothing was changed. {}",
            help(error, &folder.to_string())
        ),
        StoreError::Full | StoreError::Locked => format!(
            "The store in {folder} cannot be opened: {error}. {}",
            help(error, &folder.to_string())
        ),
        error => format!(
            "The store in {folder} cannot be opened: {error}. Pacer has to be able to write there, \
             or in another folder that PACER_DATA_DIR names."
        ),
    })
}

/// For a store in an older form: a daemon that keeps it so. One that was replaced ends by
/// itself, so this is of another file, and can be of the same version.
fn kept_by_an_older_build(folder: &Path) -> Option<Failure> {
    let daemon = pacer_client::any_daemon(folder)?;
    (daemon.store_version != Some(SCHEMA)).then(|| {
        Failure::no_answer(format!(
            "The daemon that runs for {} is an older build of Pacer than this one, and keeps the \
             store in a form that this one cannot read. If Pacer was just updated, it ends by \
             itself in a moment. If not, `pacer setup` starts the service with this program; one \
             that you started yourself you have to end. The store is then brought up to date.",
            folder.display(),
        ))
    })
}

/// What a person can do when nothing new can be stored. `folder` is Pacer's, as they know
/// it. Empty where nothing is of use.
pub fn help(error: &StoreError, folder: &str) -> String {
    match error {
        StoreError::Full => format!("Make some room on the disk that {folder} is on."),
        StoreError::ReadOnly => format!("You need the right to write in {folder}."),
        StoreError::Locked => format!(
            "Close the one that has store.sqlite in {folder} open, such as a backup or a \
             database viewer."
        ),
        StoreError::Corrupt(_) => format!(
            "Move store.sqlite out of {folder}: the next command reads everything again that \
             Claude Code still has. What you set up (alerts, budgets, projects, the port of the \
             API) is in that file too, so you have to set that up again."
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_makes_nothing_in_the_home_of_somebody_else() {
        let (root, sam) = (Some(0), Some(1000));
        assert!(!may_write(sam, None, 0));
        assert!(!may_write(sam, sam, 0));
        assert!(may_write(sam, root, 0));
        assert!(may_write(root, None, 0));
        assert!(may_write(None, None, 0));
        // Anybody but root can only write where they may.
        assert!(may_write(sam, sam, 1000));
        assert!(may_write(root, None, 1000));
    }

    #[test]
    fn setup_is_not_for_root_in_the_home_of_somebody_else() {
        let home = Path::new("/home/sam");
        let refused = not_root_in_a_home_of_another(home, 1000, 0).unwrap_err();
        assert_eq!(
            refused.message(),
            "Run this without sudo: what root writes in /home/sam its owner could not change."
        );
        assert_eq!(refused.code, 2);
        // Root's own, and anybody in their own.
        assert!(not_root_in_a_home_of_another(Path::new("/root"), 0, 0).is_ok());
        assert!(not_root_in_a_home_of_another(home, 1000, 1000).is_ok());
    }
}
