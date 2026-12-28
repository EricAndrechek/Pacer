#![allow(clippy::disallowed_methods)] // how long threads wait for each other

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use pacer_api::About;
use pacer_domain::{Switcher, WriterId, Zone};
use pacer_ports::Clock;
use pacer_ports::testing::{ManualClock, MemoryStore};

use super::*;
use crate::hub::Parts;
use crate::testing;
use crate::token::TokenFile;

/// 2026-03-07 12:00 UTC.
const NOW: i64 = 1_772_884_800_000;

/// Longer than a thread takes to do what it was woken for, on a machine with much else to do.
const SOON: Duration = Duration::from_secs(20);
/// Long enough for an answer that is not to come to have come.
const A_WHILE: Duration = Duration::from_millis(300);

/// A connection whose answer can be read from elsewhere, and that can be kept or not.
struct Asking {
    told: Sender<Vec<u8>>,
    can_be_kept: bool,
    /// Whoever asked has gone.
    gone: Arc<AtomicBool>,
}

impl Read for Asking {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl Write for Asking {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        let _ = self.told.send(piece.to_vec());
        Ok(piece.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Line for Asking {
    fn patience(&self, _: Duration) -> io::Result<()> {
        Ok(())
    }

    fn keep(&mut self) -> Option<Box<dyn Line>> {
        let again = Self {
            told: self.told.clone(),
            can_be_kept: true,
            gone: Arc::clone(&self.gone),
        };
        self.can_be_kept.then(|| Box::new(again) as Box<dyn Line>)
    }

    fn is_gone(&mut self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }
}

/// Says the mark it was given, and in each answer that mark, the moment and what was asked.
struct Marked {
    mark: Arc<Mutex<String>>,
    answered: Arc<AtomicUsize>,
    /// Each answer takes 7 ms by this clock, where there is one.
    takes: Option<Arc<ManualClock>>,
    /// The number that each answer was asked for with.
    together: Arc<Mutex<Vec<Option<u64>>>>,
    /// Once set, the next read of the mark finds news, stored 7 s after the clock was read.
    news_in_mark: Arc<AtomicBool>,
    clock: Arc<ManualClock>,
}

impl Looks for Marked {
    fn mark(&self, _: UtcMs) -> Option<String> {
        if self.news_in_mark.swap(false, Ordering::SeqCst) {
            self.clock.set(UtcMs(self.clock.now().0 + 7_000));
            *self.mark.lock().unwrap() = "b".to_owned();
        }
        Some(self.mark.lock().unwrap().clone())
    }

    fn answer(
        &self,
        answers: &Answers<'_>,
        asked: &[(String, String)],
        together: Option<u64>,
        _: &Beside,
    ) -> StoreResult<String> {
        self.answered.fetch_add(1, Ordering::SeqCst);
        self.together.lock().unwrap().push(together);
        if let Some(clock) = &self.takes {
            clock.set(UtcMs(clock.now().0 + 7));
        }
        let mark = self.mark.lock().unwrap().clone();
        let session = given(asked, "session").unwrap_or_default();
        Ok(format!("{mark} at {} for {session}", answers.now.0))
    }
}

fn hub_at(clock: Arc<ManualClock>) -> Arc<Hub> {
    Hub::new(Parts {
        store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
        clock,
        zone: Box::new(|_| Zone::utc()),
        names: testing::names(),
        about: About::new("0", "w1".to_owned(), &[]),
        token: TokenFile::of("/nowhere".as_ref()),
        switcher: Box::new(Switcher::default),
        say: Box::new(|_| {}),
    })
}

struct World {
    hub: Arc<Hub>,
    clock: Arc<ManualClock>,
    mark: Arc<Mutex<String>>,
    answered: Arc<AtomicUsize>,
    together: Arc<Mutex<Vec<Option<u64>>>>,
    news_in_mark: Arc<AtomicBool>,
}

impl World {
    fn new() -> Self {
        Self::with(false)
    }

    /// Where each answer takes 7 ms by the clock, if `takes_time`.
    fn with(takes_time: bool) -> Self {
        let clock = Arc::new(ManualClock::at(UtcMs(NOW)));
        let hub = hub_at(clock.clone());
        let mark = Arc::new(Mutex::new("a".to_owned()));
        let answered = Arc::new(AtomicUsize::new(0));
        let together = Arc::new(Mutex::new(vec![]));
        let news_in_mark = Arc::new(AtomicBool::new(false));
        hub.look_with(Box::new(Marked {
            mark: Arc::clone(&mark),
            answered: Arc::clone(&answered),
            takes: takes_time.then(|| clock.clone()),
            together: Arc::clone(&together),
            news_in_mark: Arc::clone(&news_in_mark),
            clock: clock.clone(),
        }));
        Self {
            hub,
            clock,
            mark,
            answered,
            together,
            news_in_mark,
        }
    }

    /// Asks with `query` on a connection that can be kept: where its answer comes.
    fn ask(&self, query: &str) -> Receiver<Vec<u8>> {
        self.ask_and_go(query).0
    }

    /// As [`Self::ask`], and what says that whoever asked has gone.
    fn ask_and_go(&self, query: &str) -> (Receiver<Vec<u8>>, Arc<AtomicBool>) {
        let (told, answer) = channel();
        let gone = Arc::default();
        let mut line = Asking {
            told,
            can_be_kept: true,
            gone: Arc::clone(&gone),
        };
        answer_to(&mut line, &self.hub, query);
        (answer, gone)
    }

    fn waiting(&self) -> usize {
        self.hub.lobby().waiting().all.len()
    }

    /// The thread that has those who wait is gone, as it is once nobody does.
    fn is_empty(&self) -> bool {
        let began = Instant::now();
        loop {
            let waiting = self.hub.lobby().waiting();
            if waiting.all.is_empty() && !waiting.is_kept {
                return true;
            }
            drop(waiting);
            if began.elapsed() > SOON {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.hub.stop();
    }
}

fn answer_to(line: &mut Asking, hub: &Hub, query: &str) {
    answer(line, hub, query).unwrap();
}

/// The body of the answer that came, once the connection was let go, if it was within
/// `time`. Nothing at all where it was let go without an answer.
fn told(answer: &Receiver<Vec<u8>>, time: Duration) -> Option<String> {
    let mut all = String::new();
    let began = Instant::now();
    loop {
        let left = time.checked_sub(began.elapsed())?;
        match answer.recv_timeout(left) {
            Ok(piece) => all.push_str(&String::from_utf8(piece).unwrap()),
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    if all.is_empty() {
        return Some(all);
    }
    assert!(all.starts_with("HTTP/1.1 200 "), "{all}");
    let (_, body) = all.split_once("\r\n\r\n")?;
    Some(body.to_owned())
}

#[test]
fn without_anybody_to_answer_there_is_no_such_route() {
    let hub = hub_at(Arc::new(ManualClock::at(UtcMs(NOW))));
    let (told, answer) = channel();
    let mut line = Asking {
        told,
        can_be_kept: true,
        gone: Arc::default(),
    };
    answer_to(&mut line, &hub, "since=a&for=60000");
    let said = String::from_utf8(answer.recv().unwrap()).unwrap();
    assert!(said.starts_with("HTTP/1.1 404 "), "{said}");
}

/// About the moment it means, where that is this computer's time but for a moment: it read
/// its own clock before it asked.
#[test]
fn a_look_is_answered_at_once_about_the_moment_it_asks_about() {
    let world = World::new();
    let near = NOW - 1_500;
    let answer = world.ask(&format!("now={near}&session=s1"));
    assert_eq!(
        told(&answer, SOON),
        Some(format!("a at {near} for s1")),
        "its own moment"
    );
    for far in [NOW - 2_001, NOW + 2_001, 0] {
        let answer = world.ask(&format!("now={far}"));
        assert_eq!(told(&answer, SOON), Some(format!("a at {NOW} for ")));
    }
    let answer = world.ask("now=soon");
    assert_eq!(told(&answer, SOON), Some(format!("a at {NOW} for ")));
    assert!(world.is_empty(), "nobody waits");
}

/// A command that runs here waits for its turn no longer than it says, and reads the store
/// itself then; and it has its answer once nobody else is asked for.
#[cfg(unix)]
#[test]
fn a_command_here_does_not_wait_for_what_others_ask() {
    let world = World::new();
    let hub = &world.hub;
    let look = |patience| hub.look_here("session=s1", patience);
    let (begin, began) = channel();
    let (end, ended) = channel::<()>();
    thread::scope(|scope| {
        scope.spawn(move || {
            hub.in_its_turn(|| {
                begin.send(()).unwrap();
                ended.recv().unwrap();
            });
        });
        began.recv().unwrap();
        assert_eq!(look(Duration::from_millis(50)), None);
        let waits = scope.spawn(|| look(SOON));
        end.send(()).unwrap();
        assert_eq!(waits.join().unwrap(), Some(format!("a at {NOW} for s1")));
    });
    assert_eq!(look(Duration::ZERO), Some(format!("a at {NOW} for s1")));
}

#[test]
fn who_saw_what_there_is_waits_until_there_is_news() {
    let world = World::new();
    let first = world.ask("since=a&for=60000&session=s1");
    let second = world.ask("since=a&for=60000&session=s2");
    assert_eq!(told(&first, A_WHILE), None);
    assert_eq!(told(&second, A_WHILE), None);
    assert_eq!(world.waiting(), 2);
    assert_eq!(world.answered.load(Ordering::SeqCst), 0);

    // News of something else, as of requests: the thread looks, and nobody is answered.
    world.hub.wake_lobby();
    assert_eq!(told(&first, A_WHILE), None);
    assert_eq!(world.waiting(), 2);

    world.mark.lock().unwrap().replace_range(.., "b");
    world.clock.set(UtcMs(NOW + 7_000));
    world.hub.has_read_all();
    // About the moment that the news came at, not the one it asked at. Once each, and the
    // connection is closed: who wants more asks again.
    let now = NOW + 7_000;
    assert_eq!(told(&first, SOON), Some(format!("b at {now} for s1")));
    assert_eq!(told(&second, SOON), Some(format!("b at {now} for s2")));
    assert_eq!(world.answered.load(Ordering::SeqCst), 2);
    assert!(world.is_empty());
}

/// News stored while the thread reads the mark, after it read the clock, is answered about
/// a moment after it came: the mark counts every reading, whatever its time, and a look of
/// the moment before need not see it. (On a shared runner this came about by chance.)
#[test]
fn news_found_as_the_mark_is_read_is_answered_about_a_moment_after_it_came() {
    let world = World::new();
    let wait = world.ask("since=a&for=60000&session=s1");
    assert_eq!(told(&wait, A_WHILE), None);
    world.news_in_mark.store(true, Ordering::SeqCst);
    world.hub.wake_lobby();
    let now = NOW + 7_000;
    assert_eq!(told(&wait, SOON), Some(format!("b at {now} for s1")));
    assert!(world.is_empty());
}

/// News of a limit comes to all who wait at once, one in every session. They are answered
/// one after the other, and each about the instant at which the news was found: what a look
/// says of the limits is then the same for all of them, and whoever answers works it out once.
#[test]
fn all_who_wait_for_the_same_news_are_answered_about_one_instant() {
    let world = World::with(true);
    let ask = |nth: i32| world.ask(&format!("since=a&for=60000&session=s{nth}"));
    let waits: Vec<_> = (0..5).map(ask).collect();
    assert_eq!(world.waiting(), 5);
    world.clock.set(UtcMs(NOW + 7_000));
    world.mark.lock().unwrap().replace_range(.., "b");
    world.hub.has_read_all();
    let now = NOW + 7_000;
    for (nth, wait) in waits.iter().enumerate() {
        assert_eq!(told(wait, SOON), Some(format!("b at {now} for s{nth}")));
    }
    assert!(world.is_empty());
    // With a number that is theirs alone.
    let theirs = std::mem::take(&mut *world.together.lock().unwrap());
    assert!(theirs[0].is_some() && theirs.iter().all(|one| *one == theirs[0]));

    // Who comes next is answered with another, here or by itself.
    let later = world.ask("since=b&for=60000&session=later");
    let alone = world.ask("now=0&session=alone");
    assert!(told(&alone, SOON).is_some());
    world.mark.lock().unwrap().replace_range(.., "c");
    world.hub.has_read_all();
    assert!(told(&later, SOON).is_some());
    let next = std::mem::take(&mut *world.together.lock().unwrap());
    assert_eq!(next[0], None);
    assert!(next[1].is_some() && next[1] != theirs[0], "{next:?}");
}

/// What another program stored nobody tells the daemon: it looks every 2 s.
#[test]
fn news_that_nobody_tells_of_is_seen_within_seconds() {
    let world = World::new();
    let answer = world.ask("since=a&for=60000");
    assert_eq!(told(&answer, A_WHILE), None);
    world.mark.lock().unwrap().replace_range(.., "b");
    assert_eq!(told(&answer, SOON), Some(format!("b at {NOW} for ")));
}

#[test]
fn who_saw_something_else_is_answered_at_once() {
    let world = World::new();
    let answer = world.ask("since=before&for=60000");
    assert_eq!(told(&answer, SOON), Some(format!("a at {NOW} for ")));
    // Neither waits who says no time, or none that is one.
    for query in [
        "since=a",
        "since=a&for=0",
        "since=a&for=-5",
        "since=a&for=x",
    ] {
        let answer = world.ask(query);
        assert_eq!(
            told(&answer, SOON),
            Some(format!("a at {NOW} for ")),
            "{query}"
        );
    }
    assert!(world.is_empty());
}

#[test]
fn when_its_time_is_up_it_is_answered_with_what_there_is() {
    let world = World::new();
    let short = world.ask("since=a&for=5000&session=short");
    let long = world.ask("since=a&for=60000&session=long");
    assert_eq!(told(&short, A_WHILE), None);
    // The clock is looked at when somebody comes, and every 2 s.
    world.clock.set(UtcMs(NOW + 4_999));
    world.hub.wake_lobby();
    assert_eq!(told(&short, A_WHILE), None);
    world.clock.set(UtcMs(NOW + 5_000));
    world.hub.wake_lobby();
    let now = NOW + 5_000;
    assert_eq!(told(&short, SOON), Some(format!("a at {now} for short")));
    assert_eq!(told(&long, A_WHILE), None);
    assert_eq!(world.waiting(), 1);
}

/// However long it asks for: one that is forgotten by whoever asked is not kept for good.
#[test]
fn nobody_waits_longer_than_five_minutes() {
    let world = World::new();
    let answer = world.ask("since=a&for=86400000");
    assert_eq!(told(&answer, A_WHILE), None);
    world.clock.set(UtcMs(NOW + LONGEST_WAIT_MS));
    world.hub.wake_lobby();
    let now = NOW + LONGEST_WAIT_MS;
    assert_eq!(told(&answer, SOON), Some(format!("a at {now} for ")));
}

#[test]
fn a_connection_that_cannot_be_kept_is_answered_at_once() {
    let world = World::new();
    let (told_to, answer) = channel();
    let mut line = Asking {
        told: told_to,
        can_be_kept: false,
        gone: Arc::default(),
    };
    answer_to(&mut line, &world.hub, "since=a&for=60000");
    drop(line);
    assert_eq!(told(&answer, SOON), Some(format!("a at {NOW} for ")));
    assert!(world.is_empty());
}

#[test]
fn one_more_than_can_wait_is_answered_at_once() {
    let world = World::new();
    let waiting: Vec<_> = (0..MOST_WAITING)
        .map(|_| world.ask("since=a&for=60000"))
        .collect();
    assert_eq!(world.waiting(), MOST_WAITING);
    let one_more = world.ask("since=a&for=60000&session=late");
    assert_eq!(told(&one_more, SOON), Some(format!("a at {NOW} for late")));
    assert_eq!(world.waiting(), MOST_WAITING);
    // One thread has all of them, and answers each when there is news.
    world.mark.lock().unwrap().replace_range(.., "b");
    world.hub.wake_lobby();
    for answer in &waiting {
        assert_eq!(told(answer, SOON), Some(format!("b at {NOW} for ")));
    }
    assert!(world.is_empty());
}

/// A command that was ended while it waited is not kept waiting for, nor its connection kept
/// open: the thread asks at each glance, and lets it go without an answer.
#[test]
fn who_went_away_is_let_go_at_the_next_glance() {
    let world = World::new();
    let stays = world.ask("since=a&for=60000&session=stays");
    let (went, gone) = world.ask_and_go("since=a&for=60000&session=went");
    assert_eq!(told(&went, A_WHILE), None);
    assert_eq!(world.waiting(), 2);
    gone.store(true, Ordering::SeqCst);
    world.hub.wake_lobby();
    assert_eq!(told(&went, SOON), Some(String::new()), "it was answered");
    assert_eq!(world.waiting(), 1);
    assert_eq!(told(&stays, A_WHILE), None);
    world.mark.lock().unwrap().replace_range(.., "b");
    world.hub.wake_lobby();
    assert_eq!(told(&stays, SOON), Some(format!("b at {NOW} for stays")));
    assert_eq!(world.answered.load(Ordering::SeqCst), 1);
}

/// Its time is up by the clock on the wall, which can be set back by more than it asked to
/// wait, as a computer that had the wrong time does: it is answered then, not hours later.
#[test]
fn who_waits_while_the_clock_is_set_back_is_answered_with_what_there_is() {
    let world = World::new();
    let answer = world.ask("since=a&for=60000");
    assert_eq!(told(&answer, A_WHILE), None);
    world.clock.set(UtcMs(NOW - 1));
    world.hub.wake_lobby();
    let now = NOW - 1;
    assert_eq!(told(&answer, SOON), Some(format!("a at {now} for ")));
    assert!(world.is_empty());
}

/// Each that waits keeps a file open, and a daemon may have only so many: those that the
/// system lets it have, less what it has open besides.
#[test]
fn so_many_wait_as_the_daemon_may_have_files_open() {
    assert_eq!(may_wait(None), MOST_WAITING);
    assert_eq!(may_wait(Some(OPEN_FILES)), MOST_WAITING);
    // A service on a Mac that could not ask for more.
    assert_eq!(may_wait(Some(256)), 0);
    assert_eq!(may_wait(Some(BESIDES + 3)), 3);

    let world = World::new();
    world.hub.may_open(Some(BESIDES + 3));
    let waiting: Vec<_> = (0..3).map(|_| world.ask("since=a&for=60000")).collect();
    assert_eq!(world.waiting(), 3);
    let one_more = world.ask("since=a&for=60000&session=late");
    assert_eq!(told(&one_more, SOON), Some(format!("a at {NOW} for late")));
    world.mark.lock().unwrap().replace_range(.., "b");
    world.hub.wake_lobby();
    for answer in &waiting {
        assert_eq!(told(answer, SOON), Some(format!("b at {NOW} for ")));
    }
}

/// After news all who were told ask again at once. The thread is woken by one whose time is
/// up before everybody else's, and not by the rest: it would look at the store for each.
#[test]
fn who_comes_to_wait_wakes_the_thread_only_where_its_time_is_up_first() {
    let world = World::new();
    let woken = || world.hub.times().looks;
    let first = world.ask("since=a&for=60000");
    let before = woken();
    assert!(before > 0, "the first wakes it");
    let _same = world.ask("since=a&for=60000");
    let _later = world.ask("since=a&for=90000");
    assert_eq!(woken(), before, "it was woken for a time that is up later");
    let sooner = world.ask("since=a&for=1000");
    assert_eq!(woken(), before + 1);
    assert_eq!(world.waiting(), 4);
    world.clock.set(UtcMs(NOW + 1_000));
    world.hub.wake_lobby();
    let now = NOW + 1_000;
    assert_eq!(told(&sooner, SOON), Some(format!("a at {now} for ")));
    assert_eq!(told(&first, A_WHILE), None);
}

/// The thread is gone when nobody waits, and there again for the next.
#[test]
fn the_next_one_waits_as_the_first_did() {
    let world = World::new();
    for mark in ["b", "c", "d"] {
        let seen = world.mark.lock().unwrap().clone();
        let answer = world.ask(&format!("since={seen}&for=60000"));
        assert_eq!(told(&answer, A_WHILE), None);
        world.mark.lock().unwrap().replace_range(.., mark);
        world.hub.wake_lobby();
        assert_eq!(told(&answer, SOON), Some(format!("{mark} at {NOW} for ")));
        assert!(world.is_empty());
    }
}

/// They see that the connection is closed, and look for themselves.
#[test]
fn at_the_end_everybody_is_let_go_without_an_answer() {
    let world = World::new();
    let answer = world.ask("since=a&for=60000");
    assert_eq!(told(&answer, A_WHILE), None);
    world.hub.stop();
    assert!(world.is_empty());
    assert_eq!(told(&answer, SOON), Some(String::new()), "it was answered");
    assert_eq!(world.answered.load(Ordering::SeqCst), 0);
    // And who comes now does not wait.
    let late = world.ask("since=a&for=60000");
    assert_eq!(told(&late, SOON), Some(format!("a at {NOW} for ")));
}
