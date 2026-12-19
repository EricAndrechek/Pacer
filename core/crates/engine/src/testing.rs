//! What the tests here share: an agent that did some work, and folders to look at.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pacer_domain::{
    Extras, FolderObservation, FolderState, ModelId, ProviderId, Remote, RemoteAddress, Repository,
    Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs, WriterId,
};
use pacer_ports::testing::{FlatRules, ListSource, ManualClock, MemoryStore};
use pacer_ports::{Batch, Clock, Folders, Provider, Store, UsageSource, WriterRole};

use crate::{Engine, Freshness, NEVER, Work};

/// Noon UTC on 18 December 2026.
pub const NOON: i64 = 1_797_595_200_000;
pub const HOUR: i64 = 3_600_000;

pub fn agent() -> ProviderId {
    ProviderId::new("agent-a")
}

pub fn request(id: &str, at: i64, model: &str, folder: &str) -> Request {
    Request {
        provider: agent(),
        // Replaced by the store's own in `Machine::agent_with`.
        writer: WriterId::new("w"),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new(id, Some(format!("m-{id}"))),
        session: Some(SessionId::new("s1")),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new(model)),
        folder: Some(folder.into()),
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            input: Some(10),
            output: Some(5),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    }
}

/// What is on the disk: what each folder's `origin` is, if it is there and in a
/// repository. A folder that is not in the map is gone.
#[derive(Default)]
pub struct Disk {
    pub there: Mutex<BTreeMap<String, Option<String>>>,
    /// When the repository in a folder was made there, if that can be told.
    pub made: Mutex<BTreeMap<String, UtcMs>>,
    /// Its disk is not connected.
    pub unreachable: Mutex<Option<String>>,
    pub looks: Mutex<Vec<String>>,
    /// Every look takes this long on the clock.
    pub slow: Option<(Arc<ManualClock>, Duration)>,
}

impl Disk {
    pub fn put(&self, folder: &str, origin: Option<&str>) {
        let origin = origin.map(str::to_owned);
        self.there.lock().unwrap().insert(folder.into(), origin);
    }

    /// The folders looked at since this was last asked, sorted.
    pub fn looked_at(&self) -> Vec<String> {
        let mut looks = std::mem::take(&mut *self.looks.lock().unwrap());
        looks.sort();
        looks
    }
}

impl Folders for Disk {
    fn look(
        &self,
        provider: &ProviderId,
        writer: &WriterId,
        at: UtcMs,
        folder: &str,
    ) -> Option<FolderObservation> {
        self.looks.lock().unwrap().push(folder.into());
        if let Some((clock, time)) = &self.slow {
            clock.sleep(*time);
        }
        if self.unreachable.lock().unwrap().as_deref() == Some(folder) {
            return None;
        }
        let there = self.there.lock().unwrap().get(folder).cloned();
        let repository = there.clone().flatten().map(|origin| Repository {
            main: folder.into(),
            top: folder.into(),
            made: self.made.lock().unwrap().get(folder).copied(),
            remotes: vec![Remote {
                name: "origin".into(),
                address: RemoteAddress::parse(&origin),
                extras: Extras::default(),
            }],
            first_commits: vec!["4b825dc".into()],
            ..Repository::default()
        });
        Some(FolderObservation {
            provider: provider.clone(),
            writer: writer.clone(),
            at,
            folder: folder.into(),
            state: match there {
                None => FolderState::Gone,
                Some(None) => FolderState::Plain,
                Some(Some(_)) => FolderState::Repository,
            },
            temporary: false,
            repository,
            extras: Extras::default(),
        })
    }
}

/// A computer with a store and an agent on it.
pub struct Machine {
    pub store: MemoryStore,
    pub clock: Arc<ManualClock>,
    pub disk: Disk,
    pub rules: FlatRules,
    pub agents: Vec<Provider>,
}

impl Machine {
    pub fn new() -> Self {
        Self {
            store: MemoryStore::default(),
            clock: Arc::new(ManualClock::at(UtcMs(NOON))),
            disk: Disk::default(),
            rules: FlatRules::default(),
            agents: vec![Provider {
                id: agent(),
                name: "Agent A".into(),
                sources: vec![],
                pushed: vec![],
            }],
        }
    }

    /// The agent's log, replaced: everything it has ever done, in batches.
    pub fn agent_did(&mut self, batches: &[&[Request]]) {
        let source = self.source("log", batches);
        self.agents[0].sources = vec![source];
    }

    pub fn source(&self, id: &str, batches: &[&[Request]]) -> Arc<dyn UsageSource> {
        let batch = |requests: &&[Request]| Batch {
            facts: requests
                .iter()
                .cloned()
                .map(|mut request| {
                    request.writer = self.store.id().clone();
                    request.into()
                })
                .collect(),
            ..Batch::default()
        };
        Arc::new(ListSource {
            id: SourceId::new(id),
            batches: batches.iter().map(batch).collect(),
        })
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine::new(&self.store, &self.rules, self.clock.as_ref(), &self.disk)
    }

    pub fn work(&self) -> Work<'_> {
        Work {
            agents: &self.agents,
            writer: WriterRole::Command,
            changed: None,
            pushed: &[],
            patience: Duration::from_secs(2),
            looking: Duration::from_secs(60),
            stopping: &NEVER,
        }
    }

    pub fn catch_up(&self) -> Freshness {
        self.engine().catch_up(&self.work(), &mut |_| {})
    }

    pub fn later(&self, time: i64) {
        self.clock.sleep(Duration::from_millis(time as u64));
    }
}
