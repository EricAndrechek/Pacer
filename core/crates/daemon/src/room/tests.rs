#![allow(clippy::disallowed_methods)] // how long the thread takes to write

use std::sync::Mutex;
use std::time::Instant;

use pacer_api::About;
use pacer_domain::gate::{Live, Window};
use pacer_domain::{Fact, Switcher, WriterId, Zone};
use pacer_engine::News;
use pacer_ports::testing::{FlatRules, ManualClock, MemoryStore};
use pacer_ports::{Batch, Clock, Store, StoreError, Views, WriterRole};

use super::*;
use crate::hub::Parts;
use crate::testing::{self, reading};
use crate::token::TokenFile;

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// Read a minute ago, and read again every five: at 60%/h its limit is 94 (L3), with no burn 98.
fn window(account: &str, id: &str, percent: f64, burn: Option<f64>) -> Window {
    Window {
        account: account.to_owned(),
        id: id.to_owned(),
        label: id.to_owned(),
        counts: Counts::Everything,
        percent,
        low_by: 0.0,
        refusing: false,
        resets_in: Some(2 * 3600),
        length_ms: 5 * HOUR,
        half_hour: burn,
        ten_minutes: None,
        read_ago: Some(60),
        read_every: 300,
        read_for: Some(1800),
        live: None,
    }
}

fn judged(windows: Vec<Window>) -> Judged {
    Judged {
        windows,
        active: Some("acme".to_owned()),
        refusal_ends: None,
    }
}

fn file(rooms: &Rooms) -> RoomFile {
    serde_json::from_slice(&rooms.text()).unwrap()
}

fn line<'a>(file: &'a RoomFile, account: &str) -> &'a Line {
    file.logins
        .iter()
        .find(|line| line.account == account)
        .unwrap()
}

/// T2: a limit that rises because everyone stopped is no room. Only a level under the limit
/// that it was full at is.
#[test]
fn a_window_is_held_from_when_it_is_full_until_it_falls_under_its_limit_of_then() {
    let mut rooms = Rooms::default();
    assert!(rooms.judge(
        &judged(vec![window("acme", "5h", 94.0, Some(60.0))]),
        UtcMs(NOW)
    ));
    let first = file(&rooms);
    let held = &line(&first, "acme").full;
    assert_eq!(held.len(), 1);
    assert_eq!((held[0].limit, held[0].until), (94.0, Some(NOW + 2 * HOUR)));
    assert_eq!(file(&rooms).rev, 1);
    // Everyone stopped: no burn, and a limit of 98. And a level that climbs.
    for (minute, percent) in [(10, 94.0), (40, 95.0), (41, 94.0)] {
        let now = UtcMs(NOW + minute * MINUTE);
        rooms.judge(&judged(vec![window("acme", "5h", percent, None)]), now);
        let file = file(&rooms);
        let held = &line(&file, "acme").full;
        assert_eq!(
            (held.len(), held[0].limit, held[0].percent),
            (1, 94.0, percent)
        );
    }
    assert_eq!(file(&rooms).rev, 3);
    // Some of it was given back.
    let now = UtcMs(NOW + 42 * MINUTE);
    assert!(rooms.judge(&judged(vec![window("acme", "5h", 93.0, None)]), now));
    let file = file(&rooms);
    assert!(line(&file, "acme").room);
    assert_eq!((file.rev, line(&file, "acme").full.len()), (4, 0));
}

/// A pause that began at a higher limit than the one held has room under its own: the level
/// is in the file, and a change of it is a change of the file.
#[test]
fn the_level_of_a_held_window_is_in_it() {
    let mut rooms = Rooms::default();
    rooms.judge(
        &judged(vec![window("acme", "5h", 96.27, Some(60.0))]),
        UtcMs(NOW),
    );
    let held = |rooms: &Rooms| line(&file(rooms), "acme").full[0].clone();
    assert_eq!((held(&rooms).percent, held(&rooms).refusing), (96.2, false));
    assert!(!rooms.judge(&judged(vec![window("acme", "5h", 96.29, None)]), UtcMs(NOW)));
    let refusing = Window {
        refusing: true,
        ..window("acme", "5h", 95.0, None)
    };
    assert!(rooms.judge(&judged(vec![refusing]), UtcMs(NOW)));
    assert_eq!((held(&rooms).percent, held(&rooms).refusing), (95.0, true));
    // Nobody tells of it: as it was last.
    assert!(!rooms.judge(&judged(vec![]), UtcMs(NOW)));
    assert_eq!(held(&rooms).percent, 95.0);
}

#[test]
fn of_two_limits_that_it_was_full_at_the_lower_holds() {
    let mut rooms = Rooms::default();
    rooms.judge(
        &judged(vec![window("acme", "5h", 94.0, Some(60.0))]),
        UtcMs(NOW),
    );
    // At 120%/h the limit is 88.
    let faster = window("acme", "5h", 95.0, Some(120.0));
    assert!(rooms.judge(&judged(vec![faster]), UtcMs(NOW + MINUTE)));
    assert_eq!(line(&file(&rooms), "acme").full[0].limit, 88.0);
    let now = UtcMs(NOW + 30 * MINUTE);
    rooms.judge(&judged(vec![window("acme", "5h", 90.0, None)]), now);
    assert!(!line(&file(&rooms), "acme").room);
    assert!(rooms.judge(&judged(vec![window("acme", "5h", 87.0, None)]), now));
    assert!(line(&file(&rooms), "acme").room);
}

#[test]
fn a_reset_lets_it_go_with_nothing_heard_and_so_does_another_cycle() {
    let mut rooms = Rooms::default();
    // As the engine has the reading of before the reset: due once its time is up.
    let full = |left| {
        let window = Window {
            resets_in: Some(left),
            ..window("acme", "5h", 99.0, None)
        };
        judged(vec![window])
    };
    rooms.judge(&full(2 * 3600), UtcMs(NOW));
    assert_eq!(rooms.next_reset(), Some(UtcMs(NOW + 2 * HOUR)));
    assert!(!rooms.judge(&full(1), UtcMs(NOW + 2 * HOUR - 1)));
    assert!(rooms.judge(&full(0), UtcMs(NOW + 2 * HOUR)));
    assert!(line(&file(&rooms), "acme").room);
    assert_eq!(rooms.next_reset(), None);

    let mut rooms = Rooms::default();
    rooms.judge(&full(2 * 3600), UtcMs(NOW));
    // A reading of the next window, which resets a window's length later, and is full too: that is
    // held anew.
    let now = UtcMs(NOW + MINUTE);
    assert!(rooms.judge(&full(7 * 3600 - 60), now));
    let until = line(&file(&rooms), "acme").full[0].until;
    assert_eq!(until, Some(NOW + 7 * HOUR));
    let low = Window {
        percent: 3.0,
        resets_in: Some(7 * 3600 - 60),
        ..window("acme", "5h", 3.0, None)
    };
    assert!(rooms.judge(&judged(vec![low]), now));
    assert!(line(&file(&rooms), "acme").room);
}

/// T3: that nobody speaks of a window does not make it empty, until its reset.
#[test]
fn a_window_that_nobody_tells_of_holds_until_its_reset() {
    let mut rooms = Rooms::default();
    let undated = Window {
        resets_in: None,
        ..window("acme", "week", 99.0, None)
    };
    rooms.judge(
        &judged(vec![window("acme", "5h", 99.0, None), undated]),
        UtcMs(NOW),
    );
    assert_eq!(line(&file(&rooms), "acme").full.len(), 2);
    let none = judged(vec![]);
    assert!(rooms.judge(&none, UtcMs(NOW + MINUTE)));
    let left = file(&rooms);
    let held = &line(&left, "acme").full;
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].window, "5h");
    assert!(rooms.judge(&none, UtcMs(NOW + 2 * HOUR)));
    assert!(line(&file(&rooms), "acme").room);
}

#[test]
fn each_login_has_a_line_and_each_limit_says_whose_work_it_stops() {
    let opus = Window {
        counts: Counts::Models(vec!["claude-opus-5-5".to_owned()]),
        ..window("acme", "7d-opus", 99.0, None)
    };
    let unnamed = Window {
        counts: Counts::SomeModel,
        ..window("acme", "7d-oi", 99.0, None)
    };
    let windows = vec![
        window("acme", "5h", 40.0, None),
        opus,
        unnamed,
        window("globex", "5h", 99.0, None),
        window("", "5h", 10.0, None),
    ];
    let mut rooms = Rooms::default();
    let mut judged = judged(windows);
    judged.active = Some("initech".to_owned());
    rooms.judge(&judged, UtcMs(NOW));
    let file = file(&rooms);
    let accounts: Vec<_> = file.logins.iter().map(|line| &*line.account).collect();
    assert_eq!(accounts, ["", "acme", "globex", "initech"]);
    let acme = line(&file, "acme");
    assert_eq!((acme.active, acme.room), (false, false));
    let models: Vec<_> = acme.full.iter().map(|held| held.models.clone()).collect();
    let opus = Models::These(vec!["claude-opus-5-5".to_owned()]);
    assert_eq!(models, [Models::Word("unknown".to_owned()), opus]);
    assert_eq!(
        line(&file, "globex").full[0].models,
        Models::Word("all".to_owned())
    );
    let initech = line(&file, "initech");
    assert_eq!((initech.active, initech.room), (true, true));
    assert!(line(&file, "").room);
    let text = String::from_utf8(rooms.text()).unwrap();
    assert!(text.contains(r#""models": "all""#), "{text}");
    assert!(text.ends_with("}\n"));
}

/// A daemon that starts again goes on with what the one before held, at the limit of then.
#[test]
fn a_daemon_that_starts_again_holds_what_the_one_before_held() {
    let mut rooms = Rooms::default();
    rooms.judge(
        &judged(vec![window("acme", "5h", 94.0, Some(60.0))]),
        UtcMs(NOW),
    );
    let text = rooms.text();
    let later = UtcMs(NOW + 20 * MINUTE);
    let mut again = Rooms::from_file(Some(&text), later);
    // Everyone stopped meanwhile.
    assert!(!again.judge(&judged(vec![window("acme", "5h", 94.0, None)]), later));
    assert_eq!(again.text(), text);
    assert!(again.judge(&judged(vec![window("acme", "5h", 93.0, None)]), later));
    assert_eq!(file(&again).rev, 2);
    // What it cannot read is no file.
    let mut fresh = Rooms::from_file(Some(b"\0{"), later);
    assert!(fresh.judge(&judged(vec![]), later));
    assert_eq!(file(&fresh).rev, 1);
}

/// While a window is near its limit an estimate can take it there with no reading (L5).
#[test]
fn a_window_near_its_limit_is_looked_at_for_requests() {
    let mut rooms = Rooms::default();
    rooms.judge(&judged(vec![window("acme", "5h", 60.0, None)]), UtcMs(NOW));
    assert!(!rooms.is_near);
    let last = Judging {
        revision: Revision(1),
        forecasts: 0,
        at: UtcMs(NOW),
    };
    let soon = UtcMs(NOW + 1_000);
    let used = [Changed::Usage, Changed::Sessions];
    assert_eq!(due(&rooms, last, Times::default(), soon, &used), Due::Later);
    rooms.judge(
        &judged(vec![window("acme", "5h", 90.0, Some(60.0))]),
        UtcMs(NOW),
    );
    assert!(rooms.is_near);
    assert_eq!(due(&rooms, last, Times::default(), soon, &[]), Due::Later);
    let left = Due::In(Duration::from_secs(4));
    assert_eq!(due(&rooms, last, Times::default(), soon, &used), left);
    let refit = Times {
        forecasts: 1,
        ..Times::default()
    };
    assert_eq!(due(&rooms, last, refit, soon, &[]), left);
    let later = UtcMs(NOW + 5_000);
    assert_eq!(due(&rooms, last, Times::default(), later, &used), Due::Now);
    // Held, it is not near: nothing but its fall or its reset lets it go.
    rooms.judge(
        &judged(vec![window("acme", "5h", 95.0, Some(60.0))]),
        UtcMs(NOW),
    );
    assert!(!rooms.is_near);
    assert_eq!(
        due(&rooms, last, Times::default(), later, &used),
        Due::Later
    );
}

#[test]
fn only_news_of_limits_or_logins_is_looked_at() {
    let rooms = Rooms::default();
    let last = Judging {
        revision: Revision(1),
        forecasts: 0,
        at: UtcMs(NOW),
    };
    let (times, now) = (Times::default(), UtcMs(NOW + MINUTE));
    let used = [Changed::Usage, Changed::Sessions];
    assert_eq!(due(&rooms, last, times, now, &used), Due::Later);
    assert_eq!(due(&rooms, last, times, now, &[Changed::Limits]), Due::Now);
    assert_eq!(
        due(&rooms, last, times, now, &[Changed::Accounts]),
        Due::Now
    );
    // An hour, and a clock that went back.
    assert_eq!(due(&rooms, last, times, UtcMs(NOW + HOUR), &[]), Due::Now);
    assert_eq!(due(&rooms, last, times, UtcMs(NOW - 1), &[]), Due::Now);
    // A held window's reset.
    let mut rooms = Rooms::default();
    rooms.judge(&judged(vec![window("acme", "5h", 99.0, None)]), UtcMs(NOW));
    let reset = UtcMs(NOW + 2 * HOUR + PAST_RESET_MS);
    let last = Judging {
        at: UtcMs(NOW + 2 * HOUR - MINUTE),
        ..last
    };
    assert_eq!(
        due(&rooms, last, times, UtcMs(reset.0 - 1), &[]),
        Due::Later
    );
    assert_eq!(due(&rooms, last, times, reset, &[]), Due::Now);
}

/// L5: a live estimate counts only while its reading is recent. Past that the reading is judged,
/// which can be under the limit that the estimate held the window at: room that comes with the
/// time alone, and looked at then.
#[test]
fn a_window_that_an_estimate_holds_is_looked_at_as_that_stops_counting() {
    // Read a minute ago at 90, and an estimate of 96 holds it: at 60%/h a live limit is 96.
    let live = Live {
        reading: 90.0,
        estimate: Some(96.0),
        basis: Some("own".to_owned()),
        age: 0,
    };
    let estimated = Window {
        live: Some(live),
        ..window("acme", "5h", 96.0, Some(60.0))
    };
    let mut rooms = Rooms::default();
    rooms.judge(&judged(vec![estimated]), UtcMs(NOW));
    assert_eq!(line(&file(&rooms), "acme").full.len(), 1);
    let last = Judging {
        revision: Revision(1),
        forecasts: 0,
        at: UtcMs(NOW),
    };
    let times = Times::default();
    let ends = UtcMs(NOW + (900 + 1 - 60) * 1000 + PAST_RESET_MS);
    assert_eq!(due(&rooms, last, times, UtcMs(ends.0 - 1), &[]), Due::Later);
    assert_eq!(due(&rooms, last, times, ends, &[]), Due::Now);
    // Judged on its reading, nothing ends with the time but the reset.
    let mut rooms = Rooms::default();
    rooms.judge(&judged(vec![window("acme", "5h", 99.0, None)]), UtcMs(NOW));
    assert_eq!(due(&rooms, last, times, ends, &[]), Due::Later);
}

struct World {
    store: Arc<MemoryStore>,
    clock: Arc<ManualClock>,
    hub: Arc<Hub>,
    said: Arc<Mutex<Vec<String>>>,
}

impl World {
    fn new() -> Self {
        let store = Arc::new(MemoryStore::with_id(WriterId::new("w1")));
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let said = Arc::new(Mutex::new(vec![]));
        let says = Arc::clone(&said);
        let hub = Hub::new(Parts {
            store: store.clone(),
            clock: clock.clone(),
            zone: Box::new(|_| Zone::utc()),
            names: testing::names(),
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(move |sentence| says.lock().unwrap().push(sentence.to_owned())),
        });
        Self {
            store,
            clock,
            hub,
            said,
        }
    }

    /// What the daemon said that has `word` in it.
    fn said(&self, word: &str) -> Vec<String> {
        let said = self.said.lock().unwrap();
        said.iter()
            .filter(|it| it.contains(word))
            .cloned()
            .collect()
    }

    /// The thread, with what fails tried again within moments.
    fn keep(&self, written: &Written, look: Look) {
        let room = Room {
            at: AT.to_owned(),
            put: written.put(),
            seen: Box::new(|| None),
            touch: written.touch(&self.clock),
        };
        keep_room_with(room, &self.hub, QUICK, look).unwrap();
    }

    fn file(&self) -> Option<String> {
        self.hub.about().room_file
    }

    /// As the thread that writes stores them, and then says so.
    fn store(&self, facts: Vec<Fact>) {
        let from = self.store.revision().unwrap();
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        let changes = ledger.apply(batch, &FlatRules::default()).unwrap();
        drop(ledger);
        self.hub.announce(&News {
            from,
            to: changes.revision,
            topics: changes.topics.into_iter().collect(),
            ..News::default()
        });
    }
}

/// The same as a poll of the server says it.
fn polled(account: &str, at: i64, percent: u32, ends: i64) -> Fact {
    let Fact::Limit(reading) = reading(account, at, percent, ends) else {
        unreachable!()
    };
    let source = pacer_domain::SourceId::new("usage-endpoint");
    Fact::Limit(pacer_domain::LimitReading { source, ..reading })
}

/// What was written, as `files::put_if_new` writes it: only what is not there already. And
/// how often it was asked to, as each time opens the file, how many times more it fails, and
/// when it was touched.
#[derive(Clone, Default)]
struct Written(
    Arc<Mutex<Vec<Vec<u8>>>>,
    Arc<Mutex<usize>>,
    Arc<Mutex<usize>>,
    Arc<Mutex<Vec<UtcMs>>>,
);

/// Where the daemon says the file is.
const AT: &str = "/home/acme/.local/share/pacer/room.json";

/// What fails is tried again within moments.
const QUICK: Retry = Retry {
    soon: Duration::from_millis(50),
    later: Duration::from_millis(200),
};

/// The daemon's look, as it is, but for what `fails` says of the call with that number.
fn look(fails: impl Fn(usize) -> Option<StoreError> + Send + 'static) -> (Look, Arc<Mutex<usize>>) {
    let calls = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&calls);
    let look: Look = Box::new(move |hub: &Hub| {
        let call = {
            let mut calls = counted.lock().unwrap();
            *calls += 1;
            *calls
        };
        if let Some(error) = fails(call) {
            return Err(error);
        }
        hub.in_turn(|answers| Ok((answers.judged()?, answers.now)))
    });
    (look, calls)
}

impl Written {
    fn failing(times: usize) -> Self {
        let written = Self::default();
        *written.2.lock().unwrap() = times;
        written
    }

    /// As when somebody takes the file away.
    fn take_away(&self) {
        self.0.lock().unwrap().clear();
    }

    fn put(&self) -> Put {
        let written = self.clone();
        Box::new(move |text: &[u8]| {
            *written.1.lock().unwrap() += 1;
            let mut fails = written.2.lock().unwrap();
            if *fails > 0 {
                *fails -= 1;
                return Err(io::Error::other("no space left on the disk"));
            }
            drop(fails);
            let mut all = written.0.lock().unwrap();
            let is_new = all.last().is_none_or(|last| last != text);
            if is_new {
                all.push(text.to_vec());
            }
            Ok(is_new)
        })
    }

    fn asked(&self) -> usize {
        *self.1.lock().unwrap()
    }

    /// As `files::touch` does: of a file that is not there, an error.
    fn touch(&self, clock: &Arc<ManualClock>) -> Touch {
        let (written, clock) = (self.clone(), Arc::clone(clock));
        Box::new(move || {
            if written.0.lock().unwrap().is_empty() {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            written.3.lock().unwrap().push(clock.now());
            Ok(())
        })
    }

    fn touched(&self) -> Vec<UtcMs> {
        self.3.lock().unwrap().clone()
    }

    fn all(&self) -> Vec<RoomFile> {
        let all = self.0.lock().unwrap();
        all.iter()
            .map(|text| serde_json::from_slice(text).unwrap())
            .collect()
    }

    fn until(&self, count: usize) -> Vec<RoomFile> {
        let began = Instant::now();
        while self.all().len() < count && began.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(20));
        }
        self.all()
    }
}

#[test]
fn the_file_is_written_when_a_line_changes_and_only_then() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    world.keep(&written, look(|_| None).0);
    let first = written.until(1);
    assert_eq!(first.len(), 1);
    let acme = line(&first[0], "acme");
    assert_eq!((acme.room, acme.full.len()), (false, 1), "{first:?}");

    // Requests, and the same level again: no line changes, and the file is not even opened.
    let request = testing::request(&WriterId::new("w1"), "r1", NOW - MINUTE, None);
    world.store(vec![request.into()]);
    world.store(vec![reading("acme", NOW - 2 * MINUTE, 99, NOW + 2 * HOUR)]);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!((written.all().len(), written.asked()), (1, 1));

    // Half of it given back, of the same week: a poll says so, which is believed at once.
    world.store(vec![polled("acme", NOW - MINUTE, 50, NOW + 2 * HOUR)]);
    let all = written.until(2);
    assert_eq!(all.len(), 2, "{:?}", all.last());
    assert!(line(&all[1], "acme").room);
    assert_eq!(all[1].rev, all[0].rev + 1);
    world.hub.stop();
}

/// A refusal that did not say how long it stands is over a quarter of an hour later, and nothing
/// that is stored tells of that: who waits on it would be held until the next news, or an hour.
#[test]
fn a_window_that_was_refused_is_looked_at_as_the_refusal_is_over() {
    let world = World::new();
    let Fact::Limit(read) = reading("acme", NOW - 3 * MINUTE, 40, NOW + 2 * HOUR) else {
        unreachable!()
    };
    let refused = pacer_domain::LimitReading {
        at: UtcMs(NOW - MINUTE),
        refusing: Some(true),
        amount: pacer_domain::Amount::default(),
        resets: None,
        ..read.clone()
    };
    world.store(vec![read.into(), refused.into()]);
    let written = Written::default();
    world.keep(&written, look(|_| None).0);
    let first = written.until(1);
    let held = &line(&first[0], "acme").full;
    assert_eq!((held.len(), held[0].refusing), (1, true), "{first:?}");
    // A request, which changes nothing here and wakes the thread up.
    let at = |seconds: i64| {
        let now = NOW + seconds * 1000;
        world.clock.set(UtcMs(now));
        let id = format!("r{seconds}");
        let request = testing::request(&WriterId::new("w1"), &id, now, None);
        world.store(vec![request.into()]);
    };
    at(14 * 60 - 1);
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(written.all().len(), 1);
    at(14 * 60 + 2);
    let all = written.until(2);
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(line(&all[1], "acme").room);
    world.hub.stop();
}

/// What could not be read is looked at again: soon, and then every so often, and said once.
/// The news that it was to look at is not lost.
#[test]
fn a_look_that_fails_is_made_again() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    let busy = StoreError::Busy(WriterRole::Command);
    let (look, calls) = look(move |call| (2..=4).contains(&call).then(|| busy.clone()));
    world.keep(&written, look);
    assert_eq!(written.until(1).len(), 1);
    // Half of it given back.
    world.store(vec![polled("acme", NOW - MINUTE, 50, NOW + 2 * HOUR)]);
    let all = written.until(2);
    assert_eq!(all.len(), 2);
    assert!(line(&all[1], "acme").room);
    assert_eq!(*calls.lock().unwrap(), 5);
    assert_eq!(
        world.said("cannot be read").len(),
        1,
        "{:?}",
        world.said("")
    );
    assert_eq!(world.file().as_deref(), Some(AT));
    world.hub.stop();
}

/// A file that cannot be written is written again, without news; meanwhile no gate says where
/// it is, as it may say what is no longer so.
#[test]
fn a_write_that_fails_is_made_again() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::failing(2);
    world.keep(&written, look(|_| None).0);
    assert_eq!(written.until(1).len(), 1);
    assert_eq!(written.asked(), 3);
    assert_eq!(world.said("cannot be written").len(), 1);
    assert_eq!(world.file().as_deref(), Some(AT));

    let world = World::new();
    let written = Written::failing(usize::MAX);
    world.keep(&written, look(|_| None).0);
    let began = Instant::now();
    while written.asked() < 3 && began.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(world.file(), None);
    world.hub.stop();
}

/// A fault in a look ends nothing for good: the file is kept again, from what it says.
#[test]
fn a_fault_starts_the_keeping_again() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    let (look, calls) = look(|call| {
        assert!(call > 1, "a fault in the look");
        None
    });
    world.keep(&written, look);
    assert_eq!(written.until(1).len(), 1);
    assert_eq!(*calls.lock().unwrap(), 2);
    assert_eq!(world.said("after a fault").len(), 1);
    assert_eq!(world.file().as_deref(), Some(AT));
    world.hub.stop();
}

/// Somebody took the file away: the look of every hour puts it back, though nothing changed.
#[test]
fn a_file_that_was_taken_away_is_put_back_within_the_hour() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    world.keep(&written, look(|_| None).0);
    assert_eq!(written.until(1).len(), 1);
    written.take_away();
    // Requests only, which change nothing here, and wake the thread up.
    world.clock.set(UtcMs(NOW + HOUR + MINUTE));
    let request = testing::request(&WriterId::new("w1"), "r1", NOW + HOUR, None);
    world.store(vec![request.into()]);
    assert_eq!(written.until(1).len(), 1);
    world.hub.stop();
}

/// A session that goes along with the computer's login moves only when that login does: the
/// account that answered last is not it, where sessions work on several.
#[test]
fn the_login_of_this_computer_is_the_active_one_and_nothing_else_is() {
    let world = World::new();
    let judged = |world: &World| world.hub.ask(|answers| Ok(answers.judged()?)).unwrap();
    world.store(vec![
        reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR),
        reading("globex", NOW - 2 * MINUTE, 40, NOW + 2 * HOUR),
    ]);
    assert_eq!(judged(&world).active, None);
    let link = serde_json::json!({ "provider": "agent-a", "writer": "w1", "at": NOW - HOUR,
        "account": "maker/acme", "evidence": "login_file" });
    world.store(vec![Fact::Account(serde_json::from_value(link).unwrap())]);
    let active = judged(&world).active;
    assert_eq!(active.as_deref(), Some(line_name(&judged(&world), "acme")));
    world.hub.stop();
}

/// The name the windows give the account `of` (`maker/acme` and so on).
fn line_name<'a>(judged: &'a Judged, of: &str) -> &'a str {
    let windows = judged.windows.iter();
    let mut named = windows.filter(|window| window.account.contains(of));
    named.next().map(|window| window.account.as_str()).unwrap()
}

/// While a window is held, the file is touched every five minutes, though nothing in it changes:
/// a session that waits on it gives up a file that nobody touched for a quarter of an hour. One
/// that is not there any more is put back.
#[test]
fn a_file_that_holds_a_window_is_touched_every_five_minutes() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    world.keep(&written, look(|_| None).0);
    assert_eq!(written.until(1).len(), 1);
    // Requests only, which change nothing here, and wake the thread up. A look rests a second
    // after it is made.
    let at = |minutes: i64, seconds: i64, count: usize| {
        let now = NOW + minutes * MINUTE + seconds * 1000;
        world.clock.set(UtcMs(now));
        let id = format!("r{minutes}-{seconds}");
        let request = testing::request(&WriterId::new("w1"), &id, now, None);
        world.store(vec![request.into()]);
        let began = Instant::now();
        while written.touched().len() < count && began.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(1500));
        written.touched()
    };
    assert_eq!(at(4, 59, 0), vec![]);
    assert_eq!(at(5, 1, 1), vec![UtcMs(NOW + 5 * MINUTE + 1000)]);
    assert_eq!(at(9, 0, 1).len(), 1);
    assert_eq!(at(10, 2, 2).len(), 2);
    assert_eq!(written.all().len(), 1);
    // Taken away: it cannot be touched, and is put back.
    written.take_away();
    assert_eq!(at(15, 3, 2).len(), 2);
    assert_eq!(written.until(1).len(), 1);
    world.hub.stop();
}

/// A fault that comes after every look is said once, not at every start again: a streak of
/// faults ends only with a pass from one look to the next.
#[test]
fn a_fault_after_every_look_is_said_once() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let puts = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&puts);
    let put = move |_: &[u8]| -> io::Result<bool> {
        *counted.lock().unwrap() += 1;
        panic!("a fault in the write")
    };
    let room = Room {
        at: AT.to_owned(),
        put: Box::new(put),
        seen: Box::new(|| None),
        touch: Box::new(|| Ok(())),
    };
    keep_room_with(room, &world.hub, QUICK, look(|_| None).0).unwrap();
    let began = Instant::now();
    while *puts.lock().unwrap() < 5 && began.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(*puts.lock().unwrap() >= 5);
    assert_eq!(world.said("after a fault").len(), 1);
    world.hub.stop();
}

/// While the limits cannot be read the file stays as it was, and may say what is no longer so:
/// meanwhile no gate says where it is, and a session waits with `pacer wait`.
#[test]
fn while_the_limits_cannot_be_read_no_gate_says_where_the_file_is() {
    let world = World::new();
    world.store(vec![reading("acme", NOW - 3 * MINUTE, 99, NOW + 2 * HOUR)]);
    let written = Written::default();
    let failing = Arc::new(Mutex::new(false));
    let fails = Arc::clone(&failing);
    let busy = StoreError::Busy(WriterRole::Command);
    let (look, _) = look(move |_| fails.lock().unwrap().then(|| busy.clone()));
    world.keep(&written, look);
    assert_eq!(written.until(1).len(), 1);
    assert_eq!(world.file().as_deref(), Some(AT));
    *failing.lock().unwrap() = true;
    world.store(vec![polled("acme", NOW - MINUTE, 50, NOW + 2 * HOUR)]);
    let began = Instant::now();
    while world.file().is_some() && began.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(world.file(), None);
    *failing.lock().unwrap() = false;
    let all = written.until(2);
    assert!(line(&all[1], "acme").room);
    assert_eq!(world.file().as_deref(), Some(AT));
    world.hub.stop();
}
