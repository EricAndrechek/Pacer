//! The one place that says which store, which agents and which system Pacer runs
//! with.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use pacer_api::{About, source_name};
use pacer_domain::price::PriceFileError;
use pacer_engine::{Engine, Freshness, News, Rules, State, Work, price_list};
use pacer_platform_native::git::GitFolders;
use pacer_platform_native::{Locations, SystemClock, ThisHost};
use pacer_ports::{Provider, Store, StoreError, Wake};
use pacer_source_claude::{Places, Transcripts};
use pacer_store_sqlite::SqliteStore;

use crate::Failure;
use crate::progress::Shown;

/// A newer price list than the one this build carries, if one was saved.
const PRICES: &str = "prices.json";

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// While a daemon reads a long history for the first time, a command that wants all of
/// it would wait for minutes. It says that some is missing instead.
const PATIENCE_WITH_DAEMON: Duration = Duration::from_secs(2);

pub struct Pacer {
    /// Where everything of Pacer's is.
    pub data: PathBuf,
    pub store: Arc<SqliteStore>,
    pub agents: Vec<Provider>,
    rules: Rules,
    folders: GitFolders,
    host: ThisHost,
    /// The saved price list could not be used.
    pub prices_broken: Option<PriceFileError>,
}

impl Pacer {
    /// With the agents and their transcripts, for a question about usage. One about
    /// limits will need other sources, and no transcripts.
    pub fn for_usage() -> Result<Self, Failure> {
        let here = Locations::find().ok_or_else(|| {
            Failure::no_answer("Nothing says where your home folder is. Set HOME to it.")
        })?;
        let store =
            SqliteStore::open(&here.data).map_err(|error| cannot_open(&error, &here.data))?;
        let places = Places {
            config_dir: std::env::var_os("CLAUDE_CONFIG_DIR"),
            xdg_config_home: Some(here.config.into()),
            home: here.home,
        };
        let claude = Provider {
            id: pacer_source_claude::provider(),
            name: "Claude Code".to_owned(),
            sources: vec![Arc::new(Transcripts::new(places, store.id().clone()))],
            pushed: vec![],
        };
        let saved = fs::read_to_string(here.data.join(PRICES)).ok();
        let (prices, prices_broken) = price_list(saved.as_deref());
        Ok(Self {
            data: here.data,
            store: Arc::new(store),
            agents: vec![claude],
            rules: Rules::new(&prices),
            folders: GitFolders::default(),
            host: ThisHost::new(VERSION),
            prices_broken,
        })
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine::new(
            self.store.as_ref(),
            &self.rules,
            &SystemClock,
            &self.folders,
        )
        .on(&self.host)
    }

    /// Takes in what is new, and shows on a terminal what it is waiting for. With a
    /// daemon that does this all the time there is nothing to do.
    pub fn catch_up(&self, work: &Work) -> Freshness {
        let store = self.store.id().to_string();
        let daemon = pacer_client::daemon(&self.data, VERSION, &store);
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
        let mut shown = Shown::new(&SystemClock);
        let work = Work { patience, ..*work };
        self.engine()
            .catch_up(&work, &mut |progress| shown.update(progress))
    }

    /// What people call an agent.
    pub fn agent_name(&self, id: &str) -> Option<&str> {
        let agent = self.agents.iter().find(|agent| agent.id.as_str() == id);
        agent.map(|agent| agent.name.as_str())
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
fn cannot_open(error: &StoreError, folder: &Path) -> Failure {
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
