//! Days of it, under a clock that a test moves.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use pacer_api::{About, WindowNames};
use pacer_domain::{Switcher, UtcMs, Zone};
use pacer_ports::Clock;
use pacer_ports::testing::{ManualClock, MemoryStore};

use super::*;
use crate::errands::Looked;
use crate::hub::Parts;
use crate::token::TokenFile;

const NOW: i64 = 1_797_595_200_000;
const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

struct World {
    clock: Arc<ManualClock>,
    folder: PathBuf,
    replaced: Arc<AtomicBool>,
    store_is_gone: Arc<AtomicBool>,
    /// What it finds, in turn; the last one again and again.
    finds: Arc<Mutex<VecDeque<Looked>>>,
    looks: Arc<Mutex<Vec<i64>>>,
    is_missed: Arc<AtomicBool>,
    said: Arc<Mutex<Vec<String>>>,
}

struct Daemon {
    renew: Renew,
    hub: Arc<Hub>,
}

impl Daemon {
    fn goes_on(&mut self) -> bool {
        self.renew.goes_on(&self.hub)
    }
}

impl World {
    fn new(finds: impl IntoIterator<Item = Looked>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Relaxed);
        let name = format!("pacer-renew-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self {
            clock: Arc::new(ManualClock::at(UtcMs(NOW))),
            folder,
            replaced: Arc::default(),
            store_is_gone: Arc::default(),
            finds: Arc::new(Mutex::new(finds.into_iter().collect())),
            looks: Arc::default(),
            is_missed: Arc::default(),
            said: Arc::default(),
        }
    }

    fn file(&self) -> PathBuf {
        self.folder.join("looked")
    }

    /// A daemon that was just started.
    fn start(&self) -> Daemon {
        let said = Arc::clone(&self.said);
        let hub = Hub::new(Parts {
            store: Arc::new(MemoryStore::default()),
            clock: self.clock.clone(),
            zone: Box::new(|_| Zone::utc()),
            names: WindowNames::new([]),
            about: About::new("0", "w".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(move |sentence| said.lock().unwrap().push(sentence.to_owned())),
        });
        let (replaced, clock) = (Arc::clone(&self.replaced), Arc::clone(&self.clock));
        let (finds, looks) = (Arc::clone(&self.finds), Arc::clone(&self.looks));
        let look = move || {
            looks.lock().unwrap().push(clock.now().0);
            let mut finds = finds.lock().unwrap();
            match finds.len() {
                1 => finds[0].clone(),
                _ => finds.pop_front().unwrap(),
            }
        };
        let store_is_gone = Arc::clone(&self.store_is_gone);
        let is_missed = Arc::clone(&self.is_missed);
        let every = Duration::from_secs(6 * 60 * 60);
        let look = NowAndThen::new(every, self.file(), look);
        let renew = Renew {
            is_replaced: Box::new(move || replaced.load(Relaxed)),
            look: Some(look.sooner_if(move || is_missed.load(Relaxed))),
            store: StoreIsGone::new(move || store_is_gone.load(Relaxed)),
        };
        Daemon { renew, hub }
    }

    /// Lets that much time pass, and says after how many minutes it looked.
    fn pass(&self, daemon: &mut Daemon, time: i64) -> Vec<i64> {
        let UtcMs(from) = self.clock.now();
        while self.clock.now().0 < from + time {
            assert!(daemon.goes_on());
            self.clock.sleep(Duration::from_secs(30));
        }
        let looks = std::mem::take(&mut *self.looks.lock().unwrap());
        looks.iter().map(|at| (at - from) / MINUTE).collect()
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap())
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn read(path: &Path) -> i64 {
    fs::read_to_string(path).unwrap().parse().unwrap()
}

#[test]
fn it_looks_every_six_hours_however_often_it_is_started() {
    let world = World::new([Looked::Answered(None)]);
    let mut daemon = world.start();
    assert_eq!(world.pass(&mut daemon, DAY), [1, 361, 721, 1081]);
    let last = read(&world.file());
    assert_eq!(last, NOW + 1081 * MINUTE);

    // For an hour and a half, again and again.
    let looks: Vec<_> = (0..8)
        .map(|_| world.pass(&mut world.start(), 90 * MINUTE))
        .collect();
    let some = looks.iter().flatten().count();
    assert_eq!(some, 2, "{looks:?}");
    assert_eq!(world.said(), [""; 0]);
}

#[test]
fn what_somebody_waits_for_is_looked_for_every_hour() {
    let world = World::new([Looked::Answered(None)]);
    let mut daemon = world.start();
    assert_eq!(world.pass(&mut daemon, 2 * HOUR), [1]);
    // Not six hours after the last time, as it was longer than one ago.
    world.is_missed.store(true, Relaxed);
    assert_eq!(world.pass(&mut daemon, 3 * HOUR), [1, 61, 121]);
    // The hour is one from the last time, whoever asked then.
    assert_eq!(world.pass(&mut world.start(), 2 * HOUR), [1, 61]);
    let mut daemon = world.start();
    assert_eq!(world.pass(&mut daemon, 30 * MINUTE), [1]);
    assert_eq!(world.pass(&mut world.start(), 30 * MINUTE), [0; 0]);
    // It is there now.
    world.is_missed.store(false, Relaxed);
    assert_eq!(world.pass(&mut daemon, 12 * HOUR), [301, 661]);
}

#[test]
fn waiting_for_it_asks_nobody_more_often_who_does_not_answer() {
    let world = World::new([Looked::NoAnswer("No connection.".to_owned())]);
    world.is_missed.store(true, Relaxed);
    assert_eq!(world.pass(&mut world.start(), DAY).len(), 24);
}

#[test]
fn days_without_an_answer_are_one_line() {
    let no_answer = || Looked::NoAnswer("No connection.".to_owned());
    let world = World::new([no_answer()]);
    let mut daemon = world.start();
    assert_eq!(world.pass(&mut daemon, 10 * DAY).len(), 240);
    assert_eq!(world.said(), ["No connection."]);
    assert!(!world.file().exists());

    // The next time there is one, and the same trouble after that is news again.
    let answers = [Looked::Answered(None), no_answer()];
    *world.finds.lock().unwrap() = answers.into();
    world.pass(&mut daemon, DAY);
    assert_eq!(world.said(), ["No connection."]);
}

#[test]
fn a_release_that_cannot_be_installed_is_said_once_for_each_reason() {
    let trouble = |why: &str| Looked::Answered(Some(why.to_owned()));
    let world = World::new(["a", "a", "b"].map(trouble));
    assert_eq!(world.pass(&mut world.start(), DAY).len(), 4);
    assert_eq!(world.said(), ["a", "b"]);
}

#[test]
fn it_asks_soon_whether_it_may_look_now() {
    let world = World::new([Looked::Off, Looked::Off, Looked::Answered(None)]);
    assert_eq!(world.pass(&mut world.start(), HOUR), [1, 11, 21]);
    assert_eq!(world.said(), [""; 0]);
}

#[test]
fn a_wrong_clock_puts_nothing_off() {
    // Years ahead when it looked, and then right again.
    let world = World::new([Looked::Answered(None)]);
    world.clock.set(UtcMs(NOW + 1000 * DAY));
    let mut daemon = world.start();
    assert_eq!(world.pass(&mut daemon, HOUR), [1]);
    world.clock.set(UtcMs(NOW));
    assert_eq!(world.pass(&mut daemon, 7 * HOUR), [360]);

    fs::write(world.file(), (NOW + 1000 * DAY).to_string()).unwrap();
    assert_eq!(world.pass(&mut world.start(), HOUR), [1]);
    for nonsense in ["", "soon", "-1", "9223372036854775807"] {
        fs::write(world.file(), nonsense).unwrap();
        assert_eq!(
            world.pass(&mut world.start(), HOUR),
            [1],
            "after {nonsense:?}"
        );
    }
}

#[test]
fn it_ends_when_it_was_replaced() {
    let world = World::new([Looked::Answered(None)]);
    let mut daemon = world.start();
    world.pass(&mut daemon, HOUR);
    assert!(!daemon.hub.bell.is_stopping());
    world.replaced.store(true, Relaxed);
    assert!(!daemon.goes_on());
    assert!(daemon.hub.bell.is_stopping());
    let said = world.said();
    assert!(said[0].starts_with("Another version of Pacer"), "{said:?}");
    assert!(!daemon.goes_on());
    assert_eq!(world.said(), [""; 0]);
}

#[test]
fn it_ends_when_its_store_is_gone_for_good() {
    let world = World::new([Looked::Answered(None)]);
    let mut daemon = world.start();
    // Moved and put back between two looks, again and again.
    for is_gone in [false, true, false, true, false] {
        world.store_is_gone.store(is_gone, Relaxed);
        assert!(daemon.goes_on());
    }
    assert_eq!(world.said(), [""; 0]);
    world.store_is_gone.store(true, Relaxed);
    assert!(daemon.goes_on());
    assert!(!daemon.hub.bell.is_stopping());
    assert!(!daemon.goes_on());
    assert!(daemon.hub.bell.is_stopping());
    let said = world.said();
    assert!(said[0].starts_with("The store was moved, "), "{said:?}");
    assert!(!daemon.goes_on());
    assert_eq!(world.said(), [""; 0]);
}

#[test]
fn a_program_that_cannot_update_itself_still_sees_that_it_was_replaced() {
    let world = World::new([Looked::Answered(None)]);
    let mut daemon = world.start();
    daemon.renew.look = None;
    assert_eq!(world.pass(&mut daemon, DAY), [0; 0]);
    world.replaced.store(true, Relaxed);
    assert!(!daemon.goes_on());
}

#[test]
fn errands_take_turns_until_it_ends() {
    let world = World::new([Looked::Off]);
    let hub = world.start().hub;
    let (told, heard) = std::sync::mpsc::channel();
    let errand = |name| {
        let told = told.clone();
        Box::new(move |hub: &Hub| {
            let _ = told.send(name);
            if name == "second" {
                hub.stop();
            }
        }) as crate::Errand
    };
    crate::run_errands(vec![errand("first"), errand("second")], &hub).unwrap();
    drop(told);
    assert_eq!(heard.iter().collect::<Vec<_>>(), ["first", "second"]);
}
