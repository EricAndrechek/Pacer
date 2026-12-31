//! The steps of the loop, one by one, under a clock that stands still.

use std::sync::Mutex;
use std::sync::atomic::Ordering;

use pacer_api::{About, Changed, WindowNames};
use pacer_domain::settings::SettingName;
use pacer_domain::{
    Extras, Fact, FolderObservation, FolderState, ProviderId, SourceId, Switcher, WriterId, Zone,
};
use pacer_ports::testing::{FlatRules, ManualClock, ManualWatcher, MemoryStore};
use pacer_ports::{
    Batch, Checkpoint, Clock, Folders, Gap, Missed, OnChange, Pass, SourceError, Stop, Store,
    UsageSource, Views, Why,
};

use super::*;
use crate::hub::Parts;
use crate::online::LimitsOnline;
use crate::testing::request;
use crate::token::TokenFile;

const NOW: i64 = 1_797_595_200_000;

/// An agent's folder, as a test leaves it.
struct Folder {
    /// The store's: only of its own machine's folders can it tell anything.
    writer: WriterId,
    there: Mutex<bool>,
    facts: Mutex<Vec<Fact>>,
    /// Files in it that nobody may open.
    closed: Mutex<u64>,
    /// How it was asked: for how many changes, or for everything.
    asked: Mutex<Vec<Option<usize>>>,
    /// What happens, once, while it reads.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Folder {
    fn root() -> PathBuf {
        "/agent".into()
    }

    fn write(&self, id: &str, at: i64) {
        self.write_in("/w/acme", id, at);
    }

    fn write_in(&self, folder: &str, id: &str, at: i64) {
        let request = request(&self.writer, id, at, Some(folder));
        self.facts.lock().unwrap().push(request.into());
    }

    fn asked(&self) -> Vec<Option<usize>> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

impl UsageSource for Folder {
    fn id(&self) -> SourceId {
        SourceId::new("files")
    }

    fn wake(&self) -> Wake {
        match *self.there.lock().unwrap() {
            true => Wake::Changes(vec![Self::root()]),
            false => Wake::NotYet,
        }
    }

    fn catch_up(
        &self,
        changed: Option<&[PathBuf]>,
        _: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        self.asked.lock().unwrap().push(changed.map(<[_]>::len));
        if let Some(happens) = self.meanwhile.lock().unwrap().take() {
            happens();
        }
        out(Batch {
            facts: self.facts.lock().unwrap().clone(),
            portion: Some(Portion { files: 1, of: 1 }),
            ..Batch::default()
        })?;
        Ok(Pass {
            unread: *self.closed.lock().unwrap(),
            ..Pass::default()
        })
    }
}

/// A long history, handed over in batches as a first look at one is.
struct Long {
    writer: WriterId,
    /// What happens while it reads, after the first batch, once.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    looks: Mutex<usize>,
}

impl Long {
    const BATCHES: usize = 3;

    fn root() -> PathBuf {
        "/long".into()
    }
}

impl UsageSource for Long {
    fn id(&self) -> SourceId {
        SourceId::new("long")
    }

    fn wake(&self) -> Wake {
        Wake::Changes(vec![Self::root()])
    }

    fn catch_up(
        &self,
        _: Option<&[PathBuf]>,
        _: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        *self.looks.lock().unwrap() += 1;
        for nth in 0..Self::BATCHES {
            if nth == 1
                && let Some(happens) = self.meanwhile.lock().unwrap().take()
            {
                happens();
            }
            let request = request(&self.writer, &format!("h{nth}"), NOW, Some("/w/acme"));
            out(Batch {
                facts: vec![request.into()],
                ..Batch::default()
            })?;
        }
        Ok(Pass::default())
    }
}

/// What is gone once it is stored, as the readings in an inbox.
#[derive(Default)]
struct Readings(Mutex<Vec<Fact>>);

impl Readings {
    fn root() -> PathBuf {
        "/readings".into()
    }
}

impl UsageSource for Readings {
    fn id(&self) -> SourceId {
        SourceId::new("readings")
    }

    fn wake(&self) -> Wake {
        Wake::Changes(vec![Self::root()])
    }

    fn is_only_copy(&self) -> bool {
        true
    }

    fn catch_up(
        &self,
        _: Option<&[PathBuf]>,
        _: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        let facts = std::mem::take(&mut *self.0.lock().unwrap());
        if !facts.is_empty() {
            out(Batch {
                facts,
                only_copy: true,
                ..Batch::default()
            })?;
        }
        Ok(Pass::default())
    }
}

/// Every folder is gone, and finding that out takes a second.
struct Gone(Arc<ManualClock>);

impl Folders for Gone {
    fn look(
        &self,
        provider: &ProviderId,
        writer: &WriterId,
        at: UtcMs,
        folder: &str,
    ) -> Option<FolderObservation> {
        self.0.sleep(Duration::from_secs(1));
        Some(FolderObservation {
            provider: provider.clone(),
            writer: writer.clone(),
            at,
            folder: folder.into(),
            state: FolderState::Gone,
            temporary: false,
            repository: None,
            extras: Extras::default(),
        })
    }
}

/// Refuses to watch, as long as a test says so.
#[derive(Default)]
struct Moody {
    refuses: Mutex<bool>,
    inner: ManualWatcher,
}

impl Watcher for Moody {
    fn watch(&self, roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError> {
        match *self.refuses.lock().unwrap() {
            true => Err(PlatformError::Unavailable("a drive that says nothing")),
            false => self.inner.watch(roots, changed),
        }
    }
}

struct World {
    store: Arc<MemoryStore>,
    clock: Arc<ManualClock>,
    folder: Arc<Folder>,
    agents: [Provider; 1],
    watcher: Arc<Moody>,
    hub: Arc<Hub>,
    said: Arc<Mutex<Vec<String>>>,
}

impl World {
    fn new() -> Self {
        let store = Arc::new(MemoryStore::default());
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let folder = Arc::new(Folder {
            writer: store.id().clone(),
            there: Mutex::new(true),
            facts: Mutex::default(),
            closed: Mutex::default(),
            asked: Mutex::default(),
            meanwhile: Mutex::default(),
        });
        folder.write("r1", NOW);
        let said = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&said);
        Self {
            hub: Hub::new(Parts {
                store: store.clone(),
                clock: clock.clone(),
                zone: Box::new(|_| Zone::utc()),
                names: WindowNames::new([]),
                about: About::new("0", "w".to_owned(), &[]),
                token: TokenFile::of("/nowhere".as_ref()),
                switcher: Box::new(Switcher::default),
                say: Box::new(move |sentence| log.lock().unwrap().push(sentence.to_owned())),
            }),
            agents: [Provider {
                id: ProviderId::new("agent-a"),
                name: "Agent A".to_owned(),
                sources: vec![folder.clone()],
                pushed: vec![],
            }],
            watcher: Arc::default(),
            store,
            clock,
            folder,
            said,
        }
    }

    fn follow(&self, steps: impl FnOnce(&mut Following)) {
        let rules = FlatRules::default();
        let gone = Gone(self.clock.clone());
        let with = Follow {
            engine: Engine::new(self.store.as_ref(), &rules, self.clock.as_ref(), &gone),
            agents: &self.agents,
            watcher: self.watcher.as_ref(),
            before: &|| {},
            after: &|_| {},
        };
        steps(&mut Following::new(&with, &self.hub));
    }

    /// Output tokens of today, as whoever asks is told.
    fn output(&self) -> u64 {
        self.hub.now().unwrap().snapshot.tokens.today_output
    }

    fn is_up_to_date(&self) -> bool {
        let up_to_date = self.hub.about().up_to_date;
        up_to_date
            .iter()
            .any(|name| name.starts_with("agent-a/files "))
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap())
    }

    fn change(&self) {
        self.watcher.inner.change(&[Folder::root().join("a")]);
    }

    fn wait(&self, ms: i64) {
        self.clock.sleep(duration(ms));
    }
}

#[test]
fn what_changes_is_taken_in_and_told() {
    let world = World::new();
    world.follow(|following| {
        assert!(!world.is_up_to_date());
        following.look();
        assert!(world.is_up_to_date());
        assert_eq!(world.output(), 5);

        let news = world.hub.news();
        world.folder.write("r2", NOW);
        world.change();
        world.change();
        world.wait(1_500);
        let lag = world
            .hub
            .now()
            .unwrap()
            .snapshot
            .data_source
            .ingest_lag_seconds;
        assert_eq!(lag, Some(1));
        following.take_changes();
        assert_eq!(world.output(), 10);
        assert!(world.hub.news() > news);
        assert_eq!(world.hub.bell.waiting_since(), None);
        assert_eq!(world.folder.asked(), [None, Some(1)]);

        // Nothing is due, and then everything is looked at again.
        following.look();
        assert_eq!(world.folder.asked(), []);
        world.wait(2 * MINUTE);
        following.look();
        assert_eq!(world.folder.asked(), [None]);
    });
    assert_eq!(world.said(), [""; 0]);
}

/// It is in no store, so nothing else would tell of it.
#[test]
fn what_is_in_the_way_of_limits_is_told_once() {
    let world = World::new();
    let trouble = || world.hub.now().unwrap().snapshot.data_source.trouble;
    assert_eq!(trouble(), None);
    let news = world.hub.news();
    for _ in 0..2 {
        world.hub.limits_online(LimitsOnline::Off);
        assert_eq!(trouble(), Some(pacer_api::Why::Off.into()));
        assert_eq!(world.hub.news(), news + 1);
    }
    world
        .hub
        .limits_online(LimitsOnline::Of([(None, None)].into()));
    assert_eq!(trouble(), None);
}

#[test]
fn how_far_the_first_look_is_is_said_until_it_is_done() {
    let world = World::new();
    let now = || world.hub.store_now();
    assert!(!now().is_read && now().reading.is_none());
    let half = Reading { files: 3, of: 10 };
    let hub = Arc::clone(&world.hub);
    *world.folder.meanwhile.lock().unwrap() = Some(Box::new(move || hub.is_reading(half)));
    world.hub.is_reading(Reading { files: 1, of: 10 });
    assert_eq!(now().reading, Some(Reading { files: 1, of: 10 }));
    world.follow(|following| following.look());
    assert!(now().is_read);
    assert_eq!(now().reading, None);
    // What comes later is no history to wait for.
    world.hub.is_reading(half);
    assert_eq!(now().reading, None);
}

#[test]
fn nothing_new_is_not_told() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let news = world.hub.news();
        world.change();
        following.take_changes();
        assert_eq!(world.hub.news(), news);
    });
}

#[test]
fn what_cannot_be_watched_is_looked_at() {
    let world = World::new();
    *world.watcher.refuses.lock().unwrap() = true;
    world.follow(|following| {
        following.look();
        assert_eq!(world.output(), 5);
        assert!(!world.is_up_to_date());
        let said = world.said();
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("a drive that says nothing"), "{}", said[0]);

        world.folder.write("r2", NOW);
        world.wait(5 * SECOND);
        following.look();
        assert_eq!(world.output(), 10);
        assert_eq!(world.said(), [""; 0], "once is enough");

        *world.watcher.refuses.lock().unwrap() = false;
        world.wait(5 * SECOND);
        following.look();
        assert!(world.is_up_to_date());
    });
}

/// A command has to say so, and only one that looks for itself can.
#[test]
fn it_is_not_up_to_date_while_something_cannot_be_opened() {
    let world = World::new();
    world.follow(|following| {
        *world.folder.closed.lock().unwrap() = 1;
        following.look();
        assert!(!world.is_up_to_date());
        *world.folder.closed.lock().unwrap() = 0;
        world.wait(2 * MINUTE);
        following.look();
        assert!(world.is_up_to_date());
        *world.folder.closed.lock().unwrap() = 1;
        world.change();
        following.take_changes();
        assert!(!world.is_up_to_date());
    });
}

#[test]
fn whoever_asks_for_what_is_fresh_hears_of_it_when_it_is_stored() {
    let world = World::new();
    let is_up_to_date = || !world.hub.about_now().up_to_date.is_empty();
    world.follow(|following| {
        following.look();
        assert!(is_up_to_date());
        world.change();
        assert!(world.is_up_to_date(), "as far as it knows");
        assert!(!is_up_to_date(), "nobody takes it in");
        following.take_changes();
        assert!(is_up_to_date());
        // So much changed that nobody can say what.
        world.hub.look_again();
        following.take_changes();
        assert!(!is_up_to_date());
        following.look();
        assert!(is_up_to_date());
    });
}

#[test]
fn a_watch_that_ends_is_begun_again() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let gone = PlatformError::Unavailable("the folder is gone");
        world.watcher.inner.lose(&gone);
        world.folder.write("r2", NOW);
        following.take_changes();
        assert_eq!(world.said().len(), 1);
        following.look();
        assert!(world.is_up_to_date());
        assert_eq!(world.output(), 10);
        world.folder.write("r3", NOW);
        world.change();
        following.take_changes();
        assert_eq!(world.output(), 15);
    });
}

#[test]
fn a_folder_made_later_is_watched_from_then_on() {
    let world = World::new();
    *world.folder.there.lock().unwrap() = false;
    world.follow(|following| {
        following.look();
        assert!(!world.is_up_to_date());
        assert_eq!(world.folder.asked(), [None]);
        // It asks whether there is a folder, and reads nothing as long as there is none.
        for _ in 0..10 {
            world.wait(5 * SECOND);
            assert!(following.due() <= following.now());
            following.look();
        }
        assert_eq!(world.folder.asked(), []);
        *world.folder.there.lock().unwrap() = true;
        world.wait(5 * SECOND);
        following.look();
        assert!(world.is_up_to_date());
        assert_eq!(world.folder.asked(), [None]);

        // What is wrong there can be another thing than it was.
        *world.folder.there.lock().unwrap() = false;
        world
            .watcher
            .inner
            .lose(&PlatformError::Unavailable("the folder is gone"));
        following.take_changes();
        following.look();
        assert_eq!(world.folder.asked(), [None]);
        world.wait(5 * MINUTE);
        following.look();
        assert_eq!(world.folder.asked(), [None]);
    });
    assert_eq!(world.said().len(), 1, "that the folder is gone");
}

#[test]
fn folders_are_looked_at_a_few_at_a_time() {
    let world = World::new();
    for n in 0..40 {
        world
            .folder
            .write_in(&format!("/w/{n}"), &format!("f{n}"), NOW);
    }
    world.follow(|following| {
        following.look();
        let mut left = following.folders_left;
        assert!(left > 0);
        while left > 0 {
            assert_eq!(world.hub.about().folders_left, left);
            following.look_at_folders();
            assert!(following.folders_left < left);
            left = following.folders_left;
        }
        assert_eq!(world.hub.about().folders_left, 0);
        assert_eq!(world.folder.asked(), [None], "the files were read once");
    });
}

#[test]
fn more_than_it_can_remember_is_everything() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let paths: Vec<_> = (0..10_001)
            .map(|n| Folder::root().join(n.to_string()))
            .collect();
        world.watcher.inner.change(&paths);
        world.change();
        following.take_changes();
        following.look();
        assert_eq!(world.folder.asked(), [None, None]);
    });
}

#[test]
fn what_changed_while_a_command_writes_is_not_forgotten() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let held = world.store.writer(WriterRole::Command).unwrap();
        world.folder.write("r2", NOW);
        world.change();
        following.take_changes();
        assert_eq!(world.output(), 5);
        assert!(world.hub.bell.waiting_since().is_some());
        drop(held);
        following.take_changes();
        assert_eq!(world.output(), 10);
    });
    assert_eq!(world.said(), [""; 0]);
}

#[test]
fn a_store_that_takes_nothing_is_said_once_and_tried_again() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        world.folder.write("wrong", -1); // before 1970, which no store takes
        for _ in 0..2 {
            world.change();
            following.take_changes();
            assert!(!world.is_up_to_date());
            world.wait(TRY_AGAIN);
            following.look();
        }
        assert_eq!(world.said().len(), 1);
        world.folder.facts.lock().unwrap().pop();
        world.wait(TRY_AGAIN);
        following.look();
        assert!(world.is_up_to_date());
        assert_eq!(world.said(), ["What is new is stored again."]);
    });
}

#[test]
fn what_an_agent_sends_is_stored_whatever_comes_between() {
    let world = World::new();
    let send = |id: &str| {
        let mut sent = request(world.store.id(), id, NOW, None);
        sent.source = SourceId::new("telemetry");
        world.hub.bell.push(vec![sent.into()])
    };
    world.follow(|following| {
        following.look();
        assert!(send("r1") && send("r2"));
        following.take_changes();
        // The folder has the first one as well.
        assert_eq!(world.output(), 10);
        assert_eq!(world.hub.bell.waiting_since(), None);

        // While a command writes it waits in front of the door again.
        let busy = world.store.writer(WriterRole::Command).unwrap();
        assert!(send("r3"));
        following.take_changes();
        assert!(world.hub.bell.waiting_since().is_some());
        drop(busy);
        following.take_changes();
        assert_eq!(world.output(), 15);

        // And while the disk is full, it waits for when everything is looked at again.
        world.store.is_full.store(true, Ordering::Relaxed);
        for id in ["r4", "r5"] {
            assert!(send(id));
            following.take_changes();
        }
        world.store.is_full.store(false, Ordering::Relaxed);
        world.wait(TRY_AGAIN);
        following.look();
        assert_eq!(world.output(), 25);
        assert!(following.pushed.is_empty());
    });
}

#[test]
fn what_was_sent_right_before_the_end_is_stored() {
    let world = World::new();
    let mut sent = request(world.store.id(), "r1", NOW, None);
    sent.source = SourceId::new("telemetry");
    assert!(world.hub.bell.push(vec![sent.into()]));
    world.hub.stop();
    world.follow(|following| follow(following.with, &world.hub));
    assert_eq!(world.output(), 5);
}

/// What was sent once and not understood is in the store like what a transcript has, and
/// gets there like the rest of what is sent.
#[test]
fn what_nobody_understood_is_stored_too() {
    let world = World::new();
    let miss = |minute: i64| {
        world.wait(minute * MINUTE);
        let gap = Gap {
            at: world.clock.now().slot(),
            why: Why::Uncounted("new_tokens".to_owned()),
            client: None,
            lines: 1,
        };
        let missed = Missed {
            provider: ProviderId::new("agent-a"),
            gap,
            gone: true,
        };
        let missed = (SourceId::new("telemetry"), missed);
        world.hub.bell.miss(vec![missed]);
    };
    let lines = || {
        let missed = world.store.gaps().unwrap().value;
        assert!(missed.iter().all(|missed| missed.gone));
        missed.iter().map(|it| it.gap.lines).collect::<Vec<_>>()
    };
    world.follow(|following| {
        following.look();
        miss(0);
        assert!(world.hub.bell.waiting_since().is_some());
        following.take_changes();
        assert_eq!(lines(), [1]);
        assert_eq!(world.hub.bell.waiting_since(), None);

        // While a command writes, it waits.
        let busy = world.store.writer(WriterRole::Command).unwrap();
        miss(1);
        following.take_changes();
        assert!(world.hub.bell.waiting_since().is_some());
        drop(busy);
        following.take_changes();
        assert_eq!(lines(), [2]);
        assert_eq!(world.hub.bell.waiting_since(), None);
        miss(20);
        following.take_changes();
        assert_eq!(lines(), [2, 1]);
    });
    // After a restart nothing of it is written over.
    world.follow(|following| {
        miss(1);
        following.take_changes();
        assert_eq!(lines(), [2, 2]);
    });
}

#[test]
fn more_than_can_wait_is_counted_when_it_is_thrown_away() {
    let world = World::new();
    world.hub.telemetry(|telemetry| {
        *telemetry = Some(pacer_api::Telemetry {
            port: 1,
            last_received_at: None,
            refused: 0,
            dropped: 0,
        });
    });
    let send = |from: usize| {
        let of = |nth: usize| request(world.store.id(), &format!("r{nth}"), NOW, None).into();
        world.hub.bell.push((from..from + 3000).map(of).collect())
    };
    world.follow(|following| {
        following.look();
        let busy = world.store.writer(WriterRole::Command).unwrap();
        for from in [0, 3000] {
            assert!(send(from));
            following.take_changes();
        }
        drop(busy);
        following.take_changes();
        assert_eq!(world.output(), 5 * MOST_PUSHED as u64);
        let dropped = world.hub.about().telemetry.unwrap().dropped;
        assert_eq!(dropped, 6000 - MOST_PUSHED as u64);
    });
}

#[test]
fn somebody_can_have_everything_looked_at_again() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let due = following.due();
        world.hub.look_again();
        assert!(world.hub.bell.waiting_since().is_some());
        following.take_changes();
        assert!(following.due() < due);
        following.look();
        assert_eq!(world.hub.bell.waiting_since(), None);
    });
}

#[test]
fn what_can_never_be_stored_is_in_nobodys_way() {
    let world = World::new();
    world.follow(|following| {
        following.look();
        let good = request(world.store.id(), "r1", NOW, None);
        let mut bad = request(world.store.id(), "r2", NOW, None);
        bad.other_writers = vec![bad.writer.clone()];
        assert!(Fact::from(bad.clone()).check().is_err());
        world.hub.push(vec![bad.into(), good.into()]).unwrap();
        following.take_changes();
        assert_eq!(world.output(), 5);
        // More than fits is given back, to come again.
        let one = Fact::from(request(world.store.id(), "r3", NOW, None));
        let many = vec![one; MOST_PUSHED + 1];
        assert_eq!(world.hub.push(many).unwrap_err().len(), MOST_PUSHED + 1);
    });
}

fn is_on(world: &World, name: &SettingName) -> bool {
    let on = pacer_engine::holds(world.store.as_ref(), name).unwrap();
    on == Some(true.into())
}

#[test]
fn what_somebody_sets_is_in_every_answer_once_they_hear_of_it() {
    let world = World::new();
    let name = SettingName::AlertsOn;
    world.follow(|following| {
        following.look();
        let revision = world.store.revision().unwrap();
        let told = world.hub.want_set(name.clone(), Some(true.into()));
        assert!(told.try_recv().is_err());
        following.do_what_is_wanted();
        told.try_recv().unwrap().unwrap();
        assert!(is_on(&world, &name) && !world.hub.bell.is_pausing());
        let topics = world.hub.changes_since(Some(revision)).topics;
        // Two projects may have been made one, and an account may have another name.
        let changed = [Changed::Accounts, Changed::Projects, Changed::Settings];
        assert_eq!(topics, changed);
        // Nothing of it is waiting to be taken in.
        assert_eq!(world.hub.bell.waiting_since(), None);

        // Either it is done, or whoever asked hears that it is not.
        let busy = world.store.writer(WriterRole::Command).unwrap();
        let told = world.hub.want_set(name.clone(), None);
        following.do_what_is_wanted();
        assert!(told.try_recv().unwrap().is_err());
        drop(busy);
        assert!(is_on(&world, &name));
        let told = world.hub.want_set(name.clone(), None);
        world.hub.stop();
        assert!(told.recv().is_err() && world.hub.want_set(name, None).recv().is_err());
    });
}

/// Years of work take minutes to read for the first time.
#[test]
fn whoever_sets_something_does_not_wait_for_a_long_history() {
    let world = World::new();
    let name = SettingName::AlertsOn;
    let wants = |world: &World| {
        let (hub, name) = (Arc::clone(&world.hub), name.clone());
        let wants = move || drop(hub.want_set(name, Some(true.into())));
        *world.folder.meanwhile.lock().unwrap() = Some(Box::new(wants));
    };
    world.follow(|following| {
        wants(&world);
        following.look();
        assert!(!world.is_up_to_date() && !world.hub.read_all());
        assert_eq!(world.output(), 0);
        following.do_what_is_wanted();
        assert!(is_on(&world, &name));
        // And goes on at once.
        following.look();
        assert!(world.is_up_to_date() && world.hub.read_all());
        assert_eq!(world.output(), 5);

        wants(&world);
        world.folder.write("r2", NOW);
        world.change();
        following.take_changes();
        assert!(world.hub.bell.waiting_since().is_some());
        following.do_what_is_wanted();
        following.take_changes();
        assert_eq!(world.output(), 10);
        assert_eq!(world.hub.bell.waiting_since(), None);
    });
}

/// A reading in the inbox, or what an agent sends, does not wait until a long history is read:
/// on a first start that can take minutes, and the limits would be as late. The history goes
/// on from where it was, and does not stop again before changes may be taken in again.
#[test]
fn what_is_the_only_copy_does_not_wait_for_a_long_history() {
    let mut world = World::new();
    let readings = Arc::new(Readings::default());
    let long = Arc::new(Long {
        writer: world.store.id().clone(),
        meanwhile: Mutex::default(),
        looks: Mutex::default(),
    });
    world.agents[0].sources = vec![readings.clone(), long.clone()];
    let arrives = |id: &str| {
        let (readings, watcher) = (Arc::clone(&readings), Arc::clone(&world.watcher));
        let reading = request(world.store.id(), id, NOW, None);
        let arrives = move || {
            readings.0.lock().unwrap().push(reading.into());
            watcher.inner.change(&[Readings::root().join("a")]);
        };
        *long.meanwhile.lock().unwrap() = Some(Box::new(arrives));
    };
    world.follow(|following| {
        arrives("reading-1");
        following.look();
        // Of the history what came before, and not yet the reading.
        assert_eq!(world.output(), 5);
        assert!(!world.hub.read_all());
        assert!(world.hub.bell.waiting_since().is_some());
        following.take_changes();
        assert_eq!(world.output(), 10);

        // Then the rest, and what comes meanwhile waits until it is time.
        arrives("reading-2");
        following.look();
        assert_eq!(world.output(), 20);
        assert!(world.hub.read_all());
        assert_eq!(*long.looks.lock().unwrap(), 2);
        assert!(world.hub.bell.waiting_since().is_some());
        world.wait(APART);
        following.take_changes();
        assert_eq!(world.output(), 25);
    });
}
