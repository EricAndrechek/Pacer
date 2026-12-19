//! Several processes on one store, and what is left when one is killed. Each is this
//! test program again, running [`child`] alone in one of its roles.

#![allow(clippy::disallowed_methods)] // starts processes and waits for them

use std::io::{BufRead, BufReader, Lines, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use pacer_domain::{SourceId, UtcMs};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{
    Batch, ChangeSet, Checkpoint, Ledger, Rederive, Revision, Store, StoreError, Views, WriterRole,
};

use super::agreement::agree;
use super::dice::{Dice, request_named};
use crate::SqliteStore;
use crate::testing::Folder;

const OLD: FlatRules = FlatRules {
    nano_per_token: 3,
    nano_per_token_b: 3,
    by_remote: true,
};
const NEW: FlatRules = FlatRules {
    nano_per_token: 5,
    nano_per_token_b: 3,
    by_remote: false,
};

pub struct Process {
    child: Child,
    says: Lines<BufReader<ChildStdout>>,
}

impl Process {
    pub fn command(role: &str, folder: &Path) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        let alone = ["--exact", "--ignored", "--nocapture"];
        command
            .arg("tests::processes::child")
            .args(alone)
            .env("PACER_TEST_ROLE", role)
            .env("PACER_TEST_FOLDER", folder);
        command
    }

    fn start(role: &str, folder: &Path) -> Self {
        let mut child = Self::command(role, folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let says = BufReader::new(child.stdout.take().unwrap()).lines();
        Self { child, says }
    }

    /// The number in the next line that begins with this word.
    fn hear(&mut self, word: &str) -> u64 {
        let mut numbers = self.says.by_ref().map_while(Result::ok);
        numbers
            .find_map(|line| line.strip_prefix(word)?.trim().parse().ok())
            .unwrap()
    }

    fn kill(&mut self) {
        self.child.kill().unwrap(); // SIGKILL: it can do nothing about it
        self.child.wait().unwrap();
    }
}

#[test]
#[ignore = "a part of the tests here, which start it"]
fn child() {
    let Ok(role) = std::env::var("PACER_TEST_ROLE") else {
        return;
    };
    let folder = std::env::var_os("PACER_TEST_FOLDER").unwrap();
    if role == "make and stop" {
        let mut left: u32 = std::env::var("PACER_TEST_STEPS").unwrap().parse().unwrap();
        crate::file::make_if_missing_and(Path::new(&folder), &mut || {
            left -= 1;
            if left == 0 {
                // As a kill: an abort leaves a crash report on a Mac.
                let pid = std::process::id().to_string();
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", &pid])
                    .status();
                loop {
                    std::thread::park();
                }
            }
        })
        .unwrap();
        println!("\nmade 1");
        return;
    }
    let store = SqliteStore::open(Path::new(&folder)).unwrap();
    println!("\nopened 1");
    match role.as_str() {
        "open" => {}
        "catch up" => println!("\nadded {}", catch_up(&store, 200)),
        "daemon" => {
            let _ledger = store.writer(WriterRole::Daemon).unwrap();
            println!("\nholding 1");
            std::thread::sleep(Duration::from_secs(60)); // until killed
        }
        "write" => {
            let mut ledger = store.writer(WriterRole::Daemon).unwrap();
            for n in stopped_at(&*ledger)..u64::MAX {
                ledger.apply(history(n), &OLD).unwrap();
                println!("\nstored {n}");
            }
        }
        "rederive" => {
            let mut ledger = store.writer(WriterRole::Daemon).unwrap();
            for step in 1..u64::MAX {
                let done = ledger.rederive(&NEW, 2).unwrap() == Rederive::Done;
                println!("\nstep {step}");
                std::io::stdin().read_line(&mut String::new()).unwrap(); // to go on
                if done {
                    break;
                }
            }
        }
        "write requests" => {
            let mut ledger = store.writer(WriterRole::Daemon).unwrap();
            for n in 0..i64::MAX {
                ledger.apply(requests(n), &OLD).unwrap();
                println!("\nstored {n}");
            }
        }
        "fill and idle" => super::real::fill_and_idle(&store),
        "watch and idle" => super::real::watch_and_idle(&store),
        "ask and idle" => super::real::ask_and_idle(&store),
        other => panic!("{other}?"),
    }
}

/// What a source reads at its place `n`, and that it was read. Now and then it is a
/// lot, which a writer stores with other settings.
fn history(n: u64) -> Batch {
    let facts = if n % 8 == 5 { 600 } else { 8 };
    let mut batch = Dice::seeded(n, facts * 75).batch(facts);
    batch.checkpoints = vec![Checkpoint {
        source: SourceId::new("history"),
        item: "all".into(),
        state: Some((n + 1).to_le_bytes().to_vec()),
    }];
    batch
}

fn stopped_at(ledger: &dyn Ledger) -> u64 {
    let found = ledger.checkpoints(&SourceId::new("history"), None).unwrap();
    let state = found.first().and_then(|one| one.state.clone());
    state.map_or(0, |state| u64::from_le_bytes(state.try_into().unwrap()))
}

/// A hundred requests nobody else has, each in a slot of its own.
fn requests(n: i64) -> Batch {
    let request = |i| request_named(UtcMs((n * 100 + i) * 900_000), format!("r{n}-{i}")).into();
    Batch {
        facts: (0..100).map(request).collect(),
        ..Batch::default()
    }
}

/// As a command does it: when another is at it, wait and look again.
fn catch_up(store: &SqliteStore, to: u64) -> u64 {
    let mut added = 0;
    loop {
        match store.writer(WriterRole::Command) {
            Err(StoreError::Busy(WriterRole::Command)) => {
                std::thread::sleep(Duration::from_millis(1));
            }
            ledger => {
                let mut ledger = ledger.unwrap();
                let from = stopped_at(&*ledger);
                if from == to {
                    return added;
                }
                // A part, so that they take turns.
                for n in from..to.min(from + 7) {
                    added += new(&ledger.apply(one_request(n), &OLD).unwrap());
                }
            }
        }
    }
}

/// One new request, and the place after it.
fn one_request(n: u64) -> Batch {
    let request = request_named(UtcMs(n as i64 * 1_000), format!("r{n}"));
    Batch {
        facts: vec![request.into()],
        checkpoints: history(n).checkpoints,
        ..Batch::default()
    }
}

fn new(done: &ChangeSet) -> u64 {
    assert_eq!((done.improved, done.unchanged), (0, 0), "read twice");
    done.added as u64
}

#[test]
fn commands_at_once_do_no_work_twice() {
    let folder = Folder::new();
    let mut commands: Vec<_> = (0..4)
        .map(|_| Process::start("catch up", folder.path()))
        .collect();
    let added: u64 = commands.iter_mut().map(|one| one.hear("added")).sum();
    for one in &mut commands {
        assert!(one.child.wait().unwrap().success());
    }
    assert_eq!(added, 200);
    let store = SqliteStore::open(folder.path()).unwrap();
    assert_eq!(store.revision().unwrap(), Revision(200));
}

/// Found on Linux: a command killed while it made the store left one that SQLite could
/// not open without write access, and no later command got past that.
#[test]
fn a_store_whose_maker_was_killed_is_made_by_the_next() {
    for steps in 1.. {
        let folder = Folder::new();
        let status = Process::command("make and stop", folder.path())
            .env("PACER_TEST_STEPS", steps.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        let store = SqliteStore::open(folder.path()).unwrap();
        assert_eq!(store.revision(), Ok(Revision(0)));
        store.check().unwrap();
        drop(store.writer(WriterRole::Command).unwrap());
        if status.success() {
            assert!(steps > 8, "it was not stopped at each step");
            return;
        }
    }
}

#[test]
fn a_daemon_is_seen_and_its_death_too() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let mut daemon = Process::start("daemon", folder.path());
    daemon.hear("holding");
    for role in [WriterRole::Command, WriterRole::Daemon] {
        assert_eq!(
            store.writer(role).err(),
            Some(StoreError::Busy(WriterRole::Daemon))
        );
    }
    assert_eq!(store.revision(), Ok(Revision(0)));
    daemon.kill();
    drop(store.writer(WriterRole::Command).unwrap());
}

/// Whatever it was doing, what is left is a whole number of batches, and the sums and
/// the place to go on from are those of exactly these.
#[test]
fn a_killed_writer_leaves_whole_batches() {
    let folder = Folder::new();
    let (store, memory) = (
        SqliteStore::open(folder.path()).unwrap(),
        MemoryStore::default(),
    );
    let mut done = 0;
    for round in 0..12 {
        let mut writer = Process::start("write", folder.path());
        let told = (0..=round % 4)
            .map(|_| writer.hear("stored"))
            .last()
            .unwrap();
        // At another moment of its work each time.
        std::thread::sleep(Duration::from_micros(round * 371));
        writer.kill();
        let stopped = stopped_at(&*store.writer(WriterRole::Command).unwrap());
        assert!(stopped > told, "a batch that was said to be stored is gone");
        let mut ledger = memory.writer(WriterRole::Command).unwrap();
        for n in done..stopped {
            ledger.apply(history(n), &OLD).unwrap();
        }
        done = stopped;
        drop(ledger);
        store.check().unwrap();
        agree(&store, &memory, &mut Dice::seeded(round, 800));
    }
}

#[test]
fn a_killed_rederive_goes_on() {
    let folder = Folder::new();
    let (store, memory) = (
        SqliteStore::open(folder.path()).unwrap(),
        MemoryStore::default(),
    );
    let both = || -> [Box<dyn Ledger + '_>; 2] {
        [
            store.writer(WriterRole::Command).unwrap(),
            memory.writer(WriterRole::Command).unwrap(),
        ]
    };
    for mut ledger in both() {
        for batch in (0..3).map(requests).chain((0..60).map(history)) {
            ledger.apply(batch, &OLD).unwrap();
        }
    }
    let mut steps = 0;
    for round in 0..3 {
        let mut rederive = Process::start("rederive", folder.path());
        for _ in 0..10 {
            steps += 1;
            rederive.hear("step");
            writeln!(rederive.child.stdin.as_ref().unwrap()).unwrap();
        }
        rederive.kill(); // in the middle of the next one
        // The old rules go on answering, and taking what is new.
        agree(&store, &memory, &mut Dice::seeded(round, 800));
        // Few facts, so few of the new costs are dropped again.
        for mut ledger in both() {
            ledger.apply(history(62 + round), &OLD).unwrap();
        }
    }
    // What was done before each kill is not done again.
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    let mut left = 1;
    while ledger.rederive(&NEW, 2).unwrap() == Rederive::More {
        left += 1;
    }
    drop(ledger);
    let from_the_start = {
        let other = Folder::new();
        let other = SqliteStore::open(other.path()).unwrap();
        let mut ledger = other.writer(WriterRole::Command).unwrap();
        let known = (0..60).chain(62..65);
        for batch in (0..3).map(requests).chain(known.map(history)) {
            ledger.apply(batch, &OLD).unwrap();
        }
        let mut steps = 1;
        while ledger.rederive(&NEW, 2).unwrap() == Rederive::More {
            steps += 1;
        }
        steps
    };
    assert!(
        left < from_the_start - 15,
        "{left} steps after {steps}, of {from_the_start}"
    );
    let mut ledger = memory.writer(WriterRole::Command).unwrap();
    while ledger.rederive(&NEW, 1_000).unwrap() == Rederive::More {}
    drop(ledger);
    agree(&store, &memory, &mut Dice::seeded(9, 800));
}

#[test]
fn readers_see_whole_batches_while_one_writes() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    let mut writer = Process::start("write requests", folder.path());
    writer.hear("stored");
    // Until it stored some, however long that takes on a busy machine.
    let (mut seen, end) = (
        Vec::<Revision>::new(),
        Instant::now() + Duration::from_secs(60),
    );
    while seen.len() < 6 {
        assert!(Instant::now() < end, "nothing was written meanwhile");
        let all = store.usage(&Dice::new(vec![]).usage_query()).unwrap();
        // Each request is one change, and a batch has a hundred.
        assert_eq!(all.value[0].usage.requests, all.as_of.0);
        assert_eq!(all.as_of.0 % 100, 0);
        let last = seen.last().copied().unwrap_or_default();
        assert!(all.as_of >= last);
        if all.as_of > last {
            seen.push(all.as_of);
        }
    }
    writer.kill();
}
