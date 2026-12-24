#![allow(clippy::disallowed_methods)] // how long threads wait for each other

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Barrier};
use std::time::Instant;

use super::*;

fn nothing() {}

/// One of its own, which the test may leave behind.
fn crew(staying: usize, give_back: fn()) -> &'static Crew {
    let crew = Crew::new(
        "test-crew",
        staying,
        Duration::from_millis(100),
        Duration::from_millis(50),
        Duration::ZERO,
        give_back,
    );
    Box::leak(Box::new(crew))
}

/// `job`, and a way to tell that it is done.
fn done_by(crew: &'static Crew, job: impl FnOnce() + Send + 'static) -> Receiver<()> {
    let (done, told) = channel();
    crew.run(Box::new(move || {
        job();
        let _ = done.send(());
    }))
    .unwrap();
    told
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}");
        thread::yield_now();
    }
}

#[test]
fn a_thousand_jobs_one_after_the_other_make_one_thread() {
    let crew = crew(4, nothing);
    for _ in 0..1_000 {
        done_by(crew, || {}).recv().unwrap();
        // As the next request comes once the answer to the last one was read.
        until("the thread to wait again", || crew.state().waiting == 1);
    }
    assert_eq!(crew.counts(), (1, 1));
}

#[test]
fn as_many_are_made_as_are_busy_at_once_and_those_that_stay_stay() {
    let crew = crew(2, nothing);
    let all = Arc::new(Barrier::new(9));
    let done: Vec<_> = (0..8)
        .map(|_| {
            let all = Arc::clone(&all);
            done_by(crew, move || {
                all.wait();
            })
        })
        .collect();
    all.wait();
    done.iter().for_each(|done| done.recv().unwrap());
    assert_eq!(crew.counts(), (8, 8));
    until("the others to end", || crew.counts().0 == 2);
    // And then no fewer.
    thread::sleep(Duration::from_millis(300));
    assert_eq!(crew.counts(), (2, 8));
    for _ in 0..2 {
        let (go, wait) = channel::<()>();
        let done = done_by(crew, move || {
            let _ = wait.recv();
        });
        drop(go);
        done.recv().unwrap();
    }
    assert_eq!(crew.counts().1, 8);
}

#[test]
fn a_slow_job_holds_up_no_other() {
    let crew = crew(1, nothing);
    let (go, wait) = channel::<()>();
    let slow = done_by(crew, move || {
        let _ = wait.recv();
    });
    until("the slow one to begin", || crew.state().waiting == 0);
    let start = Instant::now();
    done_by(crew, || {}).recv().unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(slow.try_recv().is_err());
    drop(go);
    slow.recv().unwrap();
}

static GIVEN: AtomicUsize = AtomicUsize::new(0);

fn give_back() {
    GIVEN.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn memory_is_given_back_once_after_a_burst_and_not_while_one_is_answered() {
    let crew = crew(4, give_back);
    let given = || GIVEN.load(Ordering::Relaxed);
    let (go, wait) = channel::<()>();
    let slow = done_by(crew, move || {
        let _ = wait.recv();
    });
    for _ in 0..20 {
        done_by(crew, || {}).recv().unwrap();
    }
    thread::sleep(Duration::from_millis(300));
    assert_eq!(given(), 0, "while one is answered");
    drop(go);
    slow.recv().unwrap();
    until("memory to be given back", || given() == 1);
    // Nothing more to give back until something else was done.
    thread::sleep(Duration::from_millis(300));
    assert_eq!(given(), 1);
    done_by(crew, || {}).recv().unwrap();
    until("memory to be given back again", || given() == 2);
}

static TRICKLED: AtomicUsize = AtomicUsize::new(0);

fn give_back_to_trickle() {
    TRICKLED.fetch_add(1, Ordering::Relaxed);
}

#[test]
fn memory_is_given_back_no_more_often_than_its_spacing_whatever_is_asked() {
    let crew = Box::leak(Box::new(Crew::new(
        "test-crew",
        4,
        Duration::from_millis(100),
        Duration::from_millis(20),
        Duration::from_millis(600),
        give_back_to_trickle,
    )));
    let given = || TRICKLED.load(Ordering::Relaxed);
    // One every 60 ms for 1.8 s: gaps of more than the quiet, so each is a chance to give back.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1_800) {
        done_by(crew, || {}).recv().unwrap();
        thread::sleep(Duration::from_millis(60));
    }
    // The first at once, then at most one in each 600 ms.
    assert!((1..=4).contains(&given()), "{}", given());
    // What is owed is still given back, once the spacing has passed.
    let before = given();
    done_by(crew, || {}).recv().unwrap();
    until("what is owed to be given back", || given() > before);
}

#[test]
fn a_thread_whose_job_panics_is_no_member_any_more() {
    let crew = crew(4, nothing);
    let panicked = crew.run(Box::new(|| panic!("in a test")));
    panicked.unwrap();
    until("it to be gone", || crew.counts() == (0, 1));
    done_by(crew, || {}).recv().unwrap();
    assert_eq!(crew.counts(), (1, 2));
}

#[test]
fn a_job_on_its_own_takes_its_thread_with_it() {
    let crew = crew(4, nothing);
    let (go, wait) = channel::<()>();
    let (began, has_begun) = channel();
    let streaming = done_by(crew, move || {
        on_its_own();
        let _ = began.send(());
        let _ = wait.recv();
    });
    has_begun.recv().unwrap();
    assert_eq!(crew.counts(), (0, 1));
    done_by(crew, || {}).recv().unwrap();
    assert_eq!(crew.counts(), (1, 2));
    drop(go);
    streaming.recv().unwrap();
    // Not back in the crew.
    until("the other to wait", || crew.state().waiting == 1);
    assert_eq!(crew.counts(), (1, 2));
}

#[test]
fn outside_a_crew_on_its_own_does_nothing() {
    on_its_own();
    assert!(MEMBER_OF.get().is_none());
}
