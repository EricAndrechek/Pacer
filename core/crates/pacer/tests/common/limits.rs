//! A home whose limits are told by the inbox, and a clock of its own.

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use pacer_domain::{AccountId, AccountLink, Evidence, Extras, Fact, UtcMs};
use pacer_engine::{Rules, price_list};
use pacer_ports::{Batch, Store, WriterRole};
use pacer_source_claude::provider;
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

use super::{Daemon, Home};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
/// 2026-01-14T09:00:00Z.
pub const NINE: i64 = 1_768_381_200_000;

/// Names how the tests of a suite are run once more beside a daemon ([`beside_a_daemon`]):
/// `route`, where the daemon answers each look, or `store`, where the command reads the
/// store beside it as before there was such a route.
const BESIDE: &str = "PACER_TEST_BESIDE";

/// A home with a clock of its own.
pub struct World {
    /// The daemon that a suite is run beside, from the first command on, unless the test
    /// has started one of its own by then. Before the home, which it is ended before.
    beside: OnceCell<Option<Daemon>>,
    pub home: Home,
    pub now: i64,
    /// More of the environment of every command.
    pub env: BTreeMap<&'static str, String>,
    began: i64,
    told: usize,
}

impl World {
    pub fn new() -> Self {
        Self::at(NINE)
    }

    pub fn at(now: i64) -> Self {
        let home = Home::new();
        fs::create_dir_all(home.data().join("inbox")).unwrap();
        let mut env = BTreeMap::new();
        if std::env::var(BESIDE).as_deref() == Ok("store") {
            env.insert("PACER_TEST_LOOK", "off".to_owned());
        }
        let mut world = Self {
            beside: OnceCell::new(),
            home,
            now,
            env,
            began: now,
            told: 0,
        };
        world.pass(0);
        world
    }

    pub fn pass(&mut self, ms: i64) {
        self.now += ms;
        let clock = self.home.path("clock");
        fs::write(clock.with_extension("next"), self.now.to_string()).unwrap();
        fs::rename(clock.with_extension("next"), clock).unwrap();
    }

    /// What the plugin passes on of an answer to `session` just now: 5h at `percent` until
    /// `resets`, the week at 20%, and whatever `more` has.
    pub fn answer(
        &mut self,
        session: &str,
        account: &str,
        percent: i64,
        resets: i64,
        more: &Value,
    ) {
        let mut limits = json!({
            "unified-status": "allowed",
            "unified-5h-utilization": (percent as f64 / 100.0).to_string(),
            "unified-5h-reset": (resets / 1000).to_string(),
            "unified-7d-utilization": "0.2",
            "unified-7d-reset": ((self.began + 72 * HOUR) / 1000).to_string(),
        });
        for (name, value) in more.as_object().into_iter().flatten() {
            limits[name] = value.clone();
        }
        let message = json!({
            "v": 1, "at": self.now, "session": session, "client": "2.1.353",
            "account": account, "model": "claude-haiku-5-5", "status": 200, "limits": limits,
        });
        self.told += 1;
        let inbox = self.home.data().join("inbox");
        // Put there whole, under a name that a daemon leaves until then: one that sees it half
        // written keeps it only while it is new, and by this clock it is months from now.
        let unfinished = inbox.join(".unfinished");
        let mut file = fs::File::create(&unfinished).unwrap();
        file.write_all(message.to_string().as_bytes()).unwrap();
        // It comes when it says, and not later than the clock of this computer has it.
        let at = Duration::from_millis(self.now.unsigned_abs());
        file.set_modified(UNIX_EPOCH + at).unwrap();
        let name = format!("plugin-{}-{session}.json", self.told);
        fs::rename(unfinished, inbox.join(name)).unwrap();
    }

    /// Starts the daemon that the suite is run beside, if it is and none answers here yet.
    fn beside(&self) {
        self.beside.get_or_init(|| {
            let is_asked = std::env::var_os(BESIDE).is_some();
            let has_one = self.home.data().join("pacer.sock").exists();
            (is_asked && !has_one).then(|| {
                let mut command = self.home.command("daemon");
                command.env("PACER_TEST_DAEMON_CLOCK", self.home.path("clock"));
                Daemon::started(command, &self.home)
            })
        });
    }

    pub fn start(&self, line: &str, session: &str) -> Child {
        self.beside();
        // What another asked before is no sign of this one.
        let _ = fs::remove_file(self.asked());
        let mut command = self.home.command(line);
        let command = command.env("PACER_TEST_CLOCK", self.home.path("clock"));
        command.envs(&self.env);
        if !session.is_empty() {
            command.env("CLAUDE_CODE_SESSION_ID", session);
        }
        let piped = command.stdout(Stdio::piped()).stderr(Stdio::piped());
        piped.spawn().unwrap()
    }

    pub fn run(&self, line: &str, session: &str) -> (Option<i32>, String) {
        said(self.start(line, session))
    }

    /// Whether `child` sleeps now, as it asks this clock for a later time; `false` when it
    /// ended first. Then the clock can be moved on without a race: the time it waits for
    /// is fixed, and it looks again once that has come. Moved before, at a moment of its
    /// own choosing, the clock can pass before it sleeps, and it then sleeps for good: this
    /// clock moves only when it is told to.
    pub fn asleep(&self, child: &mut Child) -> bool {
        self.asleep_until(child).is_some()
    }

    /// The same, and the time that it asked this clock for.
    pub fn asleep_until(&self, child: &mut Child) -> Option<i64> {
        let start = Instant::now();
        loop {
            // Written beside it and moved here, so it is whole.
            if let Ok(until) = fs::read_to_string(self.asked()) {
                fs::remove_file(self.asked()).unwrap();
                return Some(until.parse().unwrap());
            }
            if child.try_wait().unwrap().is_some() {
                return None;
            }
            assert!(start.elapsed() < WAIT, "not asleep in {WAIT:?}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn asked(&self) -> PathBuf {
        self.home.path("clock").with_extension("asked")
    }

    pub fn verdict(&self, name: &str) -> Value {
        let file = self.home.path(&format!(".claude/pace/{name}.json"));
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    }
}

/// The computer is on this login since now, as the daemon learns it from whoever knows; without
/// a name, on one that nobody knows.
pub fn sign_in(world: &World, account: &str, evidence: Evidence) {
    let store = SqliteStore::open(&world.home.data()).unwrap();
    let link = AccountLink {
        provider: provider(),
        writer: store.id().clone(),
        at: UtcMs(world.now),
        account: (!account.is_empty()).then(|| AccountId::in_realm("anthropic", account)),
        session: None,
        login: None,
        evidence,
        plan: None,
        name: None,
        extras: Extras::default(),
    };
    let batch = Batch {
        facts: vec![Fact::from(link)],
        ..Batch::default()
    };
    // A daemon that stores something just now lets go of it in a moment.
    let start = Instant::now();
    let mut ledger = loop {
        match store.writer(WriterRole::Command) {
            Ok(ledger) => break ledger,
            Err(error) => assert!(start.elapsed() < WAIT, "{error:?}"),
        }
        thread::sleep(Duration::from_millis(5));
    };
    // As the program has them, or it would work out every cost again.
    ledger
        .apply(batch, &Rules::new(&price_list(None).0))
        .unwrap();
}

/// What a switcher writes at the moment of `world`'s clock.
pub fn beat(world: &World, active: &str, spare: bool) {
    let says = json!({"active": active, "holding": true, "targets": [], "spare": spare});
    beat_of(world, says);
}

/// The same, with all that it says.
pub fn beat_of(world: &World, mut says: Value) {
    let pace = world.home.path(".claude/pace");
    fs::create_dir_all(&pace).unwrap();
    let at = world.now / 1000;
    let (days, rest) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    says["v"] = json!(1);
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    says["updatedAt"] = json!(format!("{}T{hour:02}:{minute:02}:{second:02}Z", date(days)));
    fs::write(pace.join("next"), says.to_string()).unwrap();
    fs::rename(pace.join("next"), pace.join("rotation.json")).unwrap();
}

/// The date of a day since 1970.
fn date(days: i64) -> String {
    let (mut year, mut day) = (1970, days);
    loop {
        let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let of_year = if is_leap { 366 } else { 365 };
        if day < of_year {
            let february = if is_leap { 29 } else { 28 };
            let lengths = [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            let mut month = 0;
            while day >= lengths[month] {
                day -= lengths[month];
                month += 1;
            }
            return format!("{year:04}-{:02}-{:02}", month + 1, day + 1);
        }
        day -= of_year;
        year += 1;
    }
}

/// For as long as the slowest shared runner can take to answer; past it, an answer is
/// not coming. A wait that sleeps on a clock nobody moves would otherwise keep the test
/// for good (#821).
pub const WAIT: Duration = Duration::from_secs(120);

/// Its exit code, and everything it printed. It fails when that takes more than [`WAIT`],
/// and says what the program had said by then.
pub fn said(mut child: Child) -> (Option<i32>, String) {
    let out = all_of(child.stdout.take());
    let err = all_of(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > WAIT {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        thread::sleep(Duration::from_millis(5));
    };
    let text = [out.join().unwrap(), err.join().unwrap()].concat();
    let text = String::from_utf8(text).unwrap();
    assert!(status.is_some(), "no end in {WAIT:?}; it said: {text}");
    (status.unwrap().code(), text)
}

/// Read while it runs, so that it is never kept waiting for room in a pipe.
fn all_of(from: Option<impl Read + Send + 'static>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = vec![];
        if let Some(mut from) = from {
            from.read_to_end(&mut bytes).unwrap();
        }
        bytes
    })
}

/// Runs every test of this suite again, twice, each beside a daemon that goes by the test's
/// clock: once it answers each look in one question, and once the command reads the store
/// beside it. What a test expects is what it expects without a daemon, so all three come
/// out the same. `but` are the tests that cannot be run so, each with its reason beside it
/// where it is named.
pub fn beside_a_daemon(but: &[&str]) {
    if std::env::var_os(BESIDE).is_some() {
        return;
    }
    for way in ["route", "store"] {
        let mut again = Command::new(std::env::current_exe().unwrap());
        again.env(BESIDE, way).args(["--test-threads=2"]);
        for name in but.iter().chain(&["beside_a_daemon"]) {
            again.args(["--skip", name]);
        }
        let done = again.output().unwrap();
        let said = String::from_utf8_lossy(&done.stdout);
        assert!(
            done.status.success(),
            "beside a daemon, by the {way}:\n{said}"
        );
        let ran = said
            .lines()
            .rev()
            .find(|line| line.starts_with("test result: "));
        println!("by the {way}: {}", ran.unwrap_or_default());
    }
}
