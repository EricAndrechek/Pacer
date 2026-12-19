//! The one place that says which store, which agents and which system Pacer runs
//! with.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pacer_api::{About, source_name};
use pacer_domain::price::PriceFileError;
use pacer_domain::{SettingChange, SettingScope, UtcMs};
use pacer_engine::{Engine, Freshness, News, Rules, State, Work, price_list};
use pacer_platform_native::git::GitFolders;
use pacer_platform_native::{Locations, SystemClock, ThisHost};
use pacer_ports::{
    Batch, Clock, Provider, Rederive, Store, StoreError, StoreResult, UsageSource, Views, Wake,
    WriterRole,
};
use pacer_source_claude::{Inbox, Places, Transcripts};
use pacer_store_sqlite::SqliteStore;
use serde_json::Value;

use crate::Failure;
use crate::progress::Shown;

/// A newer price list than the one this build carries, if one was saved.
const PRICES: &str = "prices.json";

/// Where the plugin and the statusline step leave readings (`core/docs/inbox.md`).
pub const INBOX: &str = "inbox";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// While a daemon reads a long history for the first time, a command that wants all of
/// it would wait for minutes. It says that some is missing instead.
const PATIENCE_WITH_DAEMON: Duration = Duration::from_secs(2);

/// To store a setting somebody waits this many times this long for whoever writes.
const TRIES: u32 = 100;
const BETWEEN: Duration = Duration::from_millis(100);

pub fn locations() -> Result<Locations, Failure> {
    Locations::find().ok_or_else(|| {
        Failure::no_answer("Nothing says where your home folder is. Set HOME to it.")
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
    rules: Rules,
    clock: Arc<dyn Clock>,
    folders: GitFolders,
    host: ThisHost,
    /// The saved price list could not be used.
    pub prices_broken: Option<PriceFileError>,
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
        Self::open(For::Daemon, Arc::new(SystemClock))
    }

    fn open(what: For, clock: Arc<dyn Clock>) -> Result<Self, Failure> {
        let here = locations()?;
        let store =
            SqliteStore::open(&here.data).map_err(|error| cannot_open(&error, &here.data))?;
        let folder = here.data.join(INBOX);
        // Setup makes it. Until then usage is no less complete without.
        let has_inbox = what != For::Usage || folder.is_dir();
        let inbox = Arc::new(Inbox::new(folder, store.id().clone(), clock.clone()));
        let mut sources: Vec<Arc<dyn UsageSource>> = vec![];
        // First, or a daemon would know no limit until it has read a long history.
        if has_inbox {
            sources.push(inbox.clone());
        }
        if what != For::Limits {
            sources.push(Arc::new(Transcripts::new(
                places(&here),
                store.id().clone(),
            )));
        }
        let claude = Provider {
            id: pacer_source_claude::provider(),
            name: "Claude Code".to_owned(),
            sources,
            pushed: vec![],
        };
        let saved = fs::read_to_string(here.data.join(PRICES)).ok();
        let (prices, prices_broken) = price_list(saved.as_deref());
        Ok(Self {
            data: here.data,
            store: Arc::new(store),
            agents: vec![claude],
            inbox,
            rules: Rules::new(&prices),
            clock,
            folders: GitFolders::default(),
            host: ThisHost::new(VERSION),
            prices_broken,
        })
    }

    /// For who must not make one by asking.
    pub fn has_store(data: &Path) -> bool {
        data.join("store.sqlite").is_file()
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine::new(
            self.store.as_ref(),
            &self.rules,
            self.clock.as_ref(),
            &self.folders,
        )
        .on(&self.host)
    }

    /// The daemon that takes in what is new, if one answers.
    pub fn daemon(&self) -> Option<About> {
        pacer_client::daemon(&self.data, VERSION, self.store.id().as_str())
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

    /// Changes a setting of this computer.
    pub fn set(&self, key: &str, value: Value) -> StoreResult<()> {
        let mut tries = 0;
        let mut ledger = loop {
            match self.store.writer(WriterRole::Command) {
                Err(StoreError::Busy(_)) if tries < TRIES => self.clock.sleep(BETWEEN),
                answer => break answer?,
            }
            tries += 1;
        };
        while ledger.rederive(&self.rules, usize::MAX)? == Rederive::More {}
        let writer = self.store.id().clone();
        let scope = SettingScope::Machine(writer.clone());
        // The latest change counts, and the clock may have been ahead at the last one.
        let last = self.store.setting(key, &scope)?;
        let after_last = last.map_or(UtcMs(0), |last| UtcMs(last.at.0 + 1));
        let change = SettingChange {
            key: key.to_owned(),
            scope,
            value: Some(value),
            at: self.clock.now().max(after_last),
            writer,
            extras: Default::default(),
        };
        let batch = Batch {
            settings: vec![change],
            ..Batch::default()
        };
        ledger.apply(batch, &self.rules).map(drop)
    }

    /// What people call an agent.
    pub fn agent_name(&self, id: &str) -> Option<&str> {
        let agent = self.agents.iter().find(|agent| agent.id.as_str() == id);
        agent.map(|agent| agent.name.as_str())
    }
}

pub fn locations() -> Result<Locations, Failure> {
    Locations::find().ok_or_else(|| {
        Failure::no_answer("Nothing says where your home folder is. Set HOME to it.")
    })
}

/// Where Claude Code's files are.
pub fn places(here: &Locations) -> Places {
    Places {
        config_dir: std::env::var_os("CLAUDE_CONFIG_DIR"),
        xdg_config_home: Some(here.config.clone().into()),
        home: here.home.clone(),
    }
}

fn is_up_to_date(daemon: &About, agents: &[Provider]) -> bool {
    let mut sources = agents.iter().flat_map(|agent| {
        let sources = agent.sources.iter();
        sources.map(|source| match source.wake() {
            Wake::Changes(folders) => Some(source_name(&agent.id, &source.id(), &folders)),
            Wake::Every(_) => None,
        })
    });
    sources.all(|source| source.is_some_and(|source| daemon.up_to_date.contains(&source)))
}

/// In words for whoever typed the command, with what they can do about it.
pub fn cannot_open(error: &StoreError, folder: &Path) -> Failure {
    let folder = folder.display();
    Failure::no_answer(match error {
        StoreError::NewerSchema { .. } => format!(
            "The store in {folder} was written by a newer Pacer. Update this one to read it."
        ),
        StoreError::TrialSchema { .. } => format!(
            "The store in {folder} is from a trial version of Pacer, which this one cannot read. \
             Move it away, and Pacer reads your history again."
        ),
        StoreError::Corrupt(what) => {
            format!("The store in {folder} cannot be used: {what}. Nothing was changed.")
        }
        error => format!(
            "The store in {folder} cannot be opened: {error}. Pacer has to be able to write there, \
             or in another folder that PACER_DATA_DIR names."
        ),
    })
}
