//! Random days of several logins, sessions, models and clocks, all the way from the messages
//! in the inbox to the verdict. Beside it runs a model that is simple enough to be believed:
//! the newest level that was told of each limit while the clock was right.
//!
//! What has to hold is that no session is let go while a limit that binds its model is full in
//! the newest word about the login it was last heard on. And that one with plenty of room is.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use pacer_domain::{UtcMs, Zone};
use pacer_platform_native::Locations;
use pacer_ports::testing::ManualClock;
use pacer_ports::{Clock, Rederive, Store, WriterRole};
use pacer_store_sqlite::SqliteStore;
use serde_json::{Value, json};

use super::super::known::{Io, Known};
use super::super::terminal::FromStore;
use super::super::words::stamp;
use super::super::{Env, Exit, GO, PAUSE, Task, answer};
use crate::open::Pacer;
use crate::prices;

/// How many days a usual run of the tests makes up. `PACER_SEEDS=1000..9000` is for others.
const SEEDS: Range<u64> = 0..48;
const STEPS: u64 = 60;
const THREADS: u64 = 4;

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// 2026-01-14T09:00:00Z.
const NINE: i64 = 1_768_381_200_000;

/// At every bar, as one that does not move is stopped at 99%, and under every one whatever
/// is burnt.
const FULL: i64 = 99;
const ROOMY: i64 = 40;

const MODELS: [&str; 3] = ["claude-fable-5-1", "claude-opus-5-5", "claude-haiku-5-5"];
/// What the server calls the limits of the first two. The other has none of its own.
const NUMBERS: [&str; 2] = ["1", "0123456789ab"];

/// What Claude Code told a plugin once, the short window and then the week. Only the crate
/// that knows Claude Code has their names.
const USAGE: &str = include_str!("../../../../source-claude/src/readings/tests/usage-message.json");

/// The two windows that every way of telling has, with the names that Claude Code gives them.
fn windows() -> [(Which, String); 2] {
    let told: Value = serde_json::from_str(USAGE).unwrap();
    [Which::Short, Which::Week].map(|which| {
        let nth = usize::from(which == Which::Week);
        let kind = told["usage"][nth]["kind"].as_str().unwrap();
        (which, kind.to_owned())
    })
}

/// The same throws each time.
pub(super) struct Dice(pub(super) u64);

impl Dice {
    /// From 0 up to what is under `sides`.
    pub(super) fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }

    pub(super) fn between(&mut self, from: i64, to: i64) -> i64 {
        from + self.roll((to - from) as u64) as i64
    }

    pub(super) fn is(&mut self, percent: u64) -> bool {
        self.roll(100) < percent
    }

    pub(super) fn pick(&mut self, len: usize) -> usize {
        self.roll(len as u64) as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Which {
    Short,
    Week,
    /// Of one model, by its place in [`MODELS`].
    Model(usize),
}

/// What the server knows.
#[derive(Debug, Clone, Copy)]
struct Limit {
    level: i64,
    resets: i64,
}

struct Login {
    /// `None` for one that keeps its answers from plugins.
    name: Option<&'static str>,
    limits: BTreeMap<Which, Limit>,
}

struct Session {
    id: String,
    /// The login it is on, and the one it was last heard on, with when that was.
    on: usize,
    heard: Option<(usize, i64)>,
    has_plugin: bool,
    has_statusline: bool,
    /// An old Claude Code does not say when the prompt cache was used.
    has_cache: bool,
    /// How long it waited for answers.
    waited: i64,
    drawn: Option<String>,
}

/// What was told of one limit while the clock was right.
#[derive(Debug, Clone, Copy)]
struct Word {
    level: i64,
    resets: i64,
}

struct World {
    dice: Dice,
    home: PathBuf,
    /// By a clock that is right, and how far the one here is from it.
    now: i64,
    off: i64,
    was_off: bool,
    clock: Arc<ManualClock>,
    logins: Vec<Login>,
    sessions: Vec<Session>,
    words: BTreeMap<(usize, Which), Word>,
    /// The same, whatever the clock said.
    all_words: BTreeMap<(usize, Which), Word>,
    /// The minutes that a wrong clock gave to answers.
    taken: BTreeSet<i64>,
    /// The models that an answer named with the number of their limit.
    named: BTreeSet<usize>,
    files: usize,
    /// Kept as in a wait, or opened anew by each gate.
    is_kept: bool,
    kept: Option<FromStore>,
    log: Vec<String>,
    done: Done,
}

/// How often it came to what this is about, so that a day which tests nothing shows.
#[derive(Debug, Clone, Copy, Default)]
struct Done {
    stopped: u32,
    let_go: u32,
    /// After the clock was wrong.
    stopped_after: u32,
}

#[derive(Clone, Default)]
struct Screen(Rc<RefCell<String>>, Option<Arc<ManualClock>>);

impl Io for Screen {
    fn out(&mut self, text: &str) {
        self.0.borrow_mut().push_str(text);
    }

    fn err(&mut self, text: &str) {
        self.0.borrow_mut().push_str(text);
    }

    fn now(&self) -> UtcMs {
        self.1.as_ref().unwrap().now()
    }

    fn sleep(&mut self, _seconds: f64) {}
}

impl World {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let home = format!("pacer-truth-{}-{seed}", std::process::id());
        let home = std::env::temp_dir().join(home);
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("data/inbox")).unwrap();
        fs::create_dir_all(home.join(".claude/pace")).unwrap();

        // Two logins often begin with the same hour, or the same day, but not with both.
        let short = [NINE + HOUR, NINE + 3 * HOUR];
        let names = [Some("acme"), Some("globex"), None, None];
        let first = dice.pick(names.len());
        let mut logins: Vec<Login> = vec![];
        for nth in 0..2 + dice.pick(3) {
            let week = NINE + 2 * DAY + nth as i64 * 7 * HOUR;
            let mut limits = BTreeMap::new();
            let mut add = |which, resets| {
                let level = dice.between(0, 70);
                limits.insert(which, Limit { level, resets });
            };
            add(Which::Week, week);
            if dice.is(90) {
                let resets = short[dice.pick(short.len())];
                let level = dice.between(0, 90);
                limits.insert(Which::Short, Limit { level, resets });
            }
            let name = names[(first + nth) % names.len()];
            for model in 0..NUMBERS.len() {
                if name.is_some() && dice.is(60) {
                    let level = dice.between(0, 90);
                    let resets = week;
                    limits.insert(Which::Model(model), Limit { level, resets });
                }
            }
            logins.push(Login { name, limits });
        }
        let sessions = (0..2 + dice.pick(4)).map(|nth| {
            let has_plugin = dice.is(70);
            Session {
                id: format!("s{nth}"),
                on: dice.pick(logins.len()),
                heard: None,
                has_plugin,
                has_statusline: !has_plugin || dice.is(50),
                has_cache: dice.is(60),
                waited: 0,
                drawn: None,
            }
        });
        let sessions = sessions.collect();
        Self {
            home,
            now: NINE,
            off: 0,
            clock: Arc::new(ManualClock::at(UtcMs(NINE))),
            logins,
            sessions,
            words: BTreeMap::new(),
            all_words: BTreeMap::new(),
            taken: BTreeSet::new(),
            named: BTreeSet::new(),
            files: 0,
            is_kept: dice.is(50),
            kept: None,
            log: vec![],
            done: Done::default(),
            was_off: false,
            dice,
        }
    }

    fn env(&self, session: &str) -> Env {
        let home = self.home.to_str().unwrap().to_owned();
        let all = [
            ("HOME", home),
            ("CLAUDE_CODE_SESSION_ID", session.to_owned()),
        ];
        all.map(|(name, value)| (name.to_owned(), value))
            .into_iter()
            .collect()
    }

    fn known(&self) -> FromStore {
        let here = Locations {
            home: self.home.clone(),
            data: self.home.join("data"),
            usual_data: self.home.join("data"),
            config: self.home.join(".config"),
            settings: self.home.join("data/settings.toml"),
        };
        let pacer = Pacer::for_limits_at(here, self.clock.clone());
        FromStore::new(self.clock.clone(), self.env(""), pacer.ok())
    }

    fn here(&self) -> i64 {
        self.now + self.off
    }

    fn pass(&mut self, ms: i64) {
        self.now += ms;
        self.clock.set(UtcMs(self.here()));
    }

    fn note(&mut self, text: String) {
        let at = (self.now - NINE) / MINUTE;
        let off = self.off / MINUTE;
        self.log.push(format!("{at:>5} min ({off:+}): {text}"));
    }

    fn leave(&mut self, kind: &str, text: &str) {
        self.files += 1;
        let path = self
            .home
            .join(format!("data/inbox/{kind}-{}-1.json", self.files));
        fs::write(&path, text).unwrap();
        let written = UNIX_EPOCH + Duration::from_millis(self.here() as u64);
        let file = File::options().append(true).open(&path).unwrap();
        file.set_modified(written).unwrap();
    }

    /// A session asks, and says what came of it.
    fn ask(&mut self, nth: usize, model: usize) {
        let minute = self.here().div_euclid(MINUTE);
        if self.taken.contains(&minute) {
            // Two answers of one minute are one to the store (`core/docs/later.md`).
            return;
        }
        if self.off != 0 {
            self.taken.insert(minute);
        }
        let now = self.now;
        let on = self.sessions[nth].on;
        for (which, limit) in &mut self.logins[on].limits {
            if limit.resets <= now {
                limit.level = 0;
                limit.resets = match which {
                    // It begins with the first request, by the clock's ten minutes.
                    Which::Short => (now + 5 * HOUR) / (10 * MINUTE) * 10 * MINUTE,
                    _ => limit.resets + 7 * DAY,
                };
            }
        }
        let binds = |which: &Which| !matches!(which, Which::Model(of) if *of != model);
        let is_full = {
            let mut limits = self.logins[on].limits.iter();
            limits.any(|(which, limit)| binds(which) && limit.level >= 100)
        };
        for (which, limit) in &mut self.logins[on].limits {
            if binds(which) && !is_full {
                let most = if *which == Which::Week { 8 } else { 35 };
                limit.level = (limit.level + self.dice.between(0, most)).min(100);
            }
        }
        let limits = self.logins[on].limits.clone();
        let name = self.logins[on].name;
        let session = &mut self.sessions[nth];
        session.waited += 1 + self.dice.between(0, 5_000);
        let (has_plugin, has_statusline) = (session.has_plugin, session.has_statusline);
        let levels: Vec<_> = limits
            .iter()
            .map(|(which, it)| (*which, it.level))
            .collect();
        self.note(format!(
            "s{nth} asks {} on login {on} ({name:?}){}{}: {levels:?}{}",
            MODELS[model],
            if has_plugin { ", plugin" } else { "" },
            if has_statusline { ", statusline" } else { "" },
            if is_full { ", refused" } else { "" }
        ));
        let mut told = vec![Which::Short, Which::Week];
        if has_plugin {
            match name {
                Some(name) => {
                    self.plugin(nth, name, model, &limits, is_full);
                    told.extend((0..NUMBERS.len()).map(Which::Model));
                }
                None => self.usage(nth, &limits),
            }
        }
        if has_statusline {
            self.statusline(nth, &limits);
        }
        // A clock that was set back gives an answer a date before those that are known, and
        // nothing shows it. It is whole again when it is right and the session asks.
        self.sessions[nth].heard = (self.off >= 0).then_some((on, self.now));
        for which in told {
            if let Some(Limit { level, resets }) = limits.get(&which).copied() {
                let word = Word { level, resets };
                self.all_words.insert((on, which), word);
                if self.off == 0 {
                    self.words.insert((on, which), word);
                }
            }
        }
    }

    fn plugin(
        &mut self,
        nth: usize,
        name: &str,
        model: usize,
        limits: &BTreeMap<Which, Limit>,
        is_full: bool,
    ) {
        let mut said = json!({"unified-status": if is_full { "rejected" } else { "allowed" }});
        for (which, word) in [(Which::Short, "5h"), (Which::Week, "7d")] {
            if let Some(limit) = limits.get(&which) {
                let level = limit.level as f64 / 100.0;
                said[format!("unified-{word}-utilization")] = json!(level.to_string());
                said[format!("unified-{word}-reset")] = json!((limit.resets / 1000).to_string());
            }
        }
        let scope = |limit: &Limit| {
            let (level, resets) = (limit.level as f64 / 100.0, limit.resets / 1000);
            json!({"utilization": level, "resets_at": resets, "at_limit": limit.level >= 100})
        };
        let mut scopes = json!({});
        for (of, number) in NUMBERS.into_iter().enumerate() {
            let Some(limit) = limits.get(&Which::Model(of)) else {
                continue;
            };
            let mut scope = scope(limit);
            if of == model {
                scope["usage_scope"] = json!(number);
                scopes["claimed"] = scope;
                self.named.insert(of);
            } else {
                scopes["others"][number] = scope;
            }
        }
        said["unified-usage-scopes"] = json!(scopes.to_string());
        let message = json!({
            "v": 1, "at": self.here(), "session": self.sessions[nth].id, "client": "2.1.353",
            "account": name, "model": MODELS[model], "status": if is_full { 429 } else { 200 },
            "limits": said,
        });
        self.leave("plugin", &message.to_string());
    }

    fn usage(&mut self, nth: usize, limits: &BTreeMap<Which, Limit>) {
        let usage = windows().into_iter().filter_map(|(which, kind)| {
            let limit = limits.get(&which)?;
            let resets = stamp(UtcMs(limit.resets));
            Some(json!({"kind": kind, "percentUsed": limit.level, "resetsAt": resets}))
        });
        let message = json!({
            "v": 1, "at": self.here(), "session": self.sessions[nth].id, "client": "2.1.353",
            "usage": usage.collect::<Vec<_>>(),
        });
        self.leave("usage", &message.to_string());
    }

    fn statusline(&mut self, nth: usize, limits: &BTreeMap<Which, Limit>) {
        let here = self.here();
        let session = &mut self.sessions[nth];
        let mut levels = json!({});
        for (which, kind) in windows() {
            if let Some(limit) = limits.get(&which) {
                levels[kind] =
                    json!({"used_percentage": limit.level, "resets_at": limit.resets / 1000});
            }
        }
        let mut message = json!({
            "session_id": session.id, "model": {"id": MODELS[2]}, "version": "2.1.353",
            "cost": {"total_api_duration_ms": session.waited}, "rate_limits": levels,
        });
        if session.has_cache {
            message["prompt_cache"] = json!({"ttl": "1h", "expires_at": here / 1000 + 3600});
        }
        session.drawn = Some(message.to_string());
        self.redraw(nth);
    }

    fn redraw(&mut self, nth: usize) {
        if let Some(drawn) = self.sessions[nth].drawn.clone() {
            self.leave("statusline", &drawn);
        }
    }

    /// What `pacer gate` says to a session.
    fn gate(&mut self, nth: usize, model: usize, is_busy: bool) -> (Exit, String) {
        let session = self.sessions[nth].id.clone();
        let mut known = self.kept.take().unwrap_or_else(|| self.known());
        // Somebody else writes, so that nothing can be stored. Whoever does so has looked at
        // the clock first.
        let data = self.home.join("data");
        let (_, rules) = prices::Saved::read(&data);
        let other = SqliteStore::open(&data).unwrap();
        let writer = is_busy.then(|| {
            let mut ledger = other.writer(WriterRole::Daemon).unwrap();
            while ledger.rederive(&rules, usize::MAX).unwrap() == Rederive::More {}
            ledger.clock_says(self.clock.now(), &rules).unwrap();
            ledger
        });
        let mut screen = Screen(Rc::default(), Some(self.clock.clone()));
        let mut words = lexopt::Parser::from_args(["--model", MODELS[model]]);
        let zone = Zone::utc();
        let env = self.env(&session);
        let exit = answer(Task::Gate, &mut words, &env, &mut screen, &mut known, &zone);
        if std::env::var_os("PACER_SEEDS_SHOW").is_some() {
            let mut words = lexopt::Parser::from_args(["--account", "all"]);
            let task = Task::Report;
            answer(task, &mut words, &env, &mut screen, &mut known, &zone);
            let id = &self.sessions[nth].id;
            let session = known.session(id, self.clock.now());
            screen.out(&format!("{session:?}"));
        }
        drop(writer);
        self.kept = self.is_kept.then_some(known);
        let said = screen.0.borrow().trim().to_owned();
        (exit, said)
    }

    /// Whether the gate knows whose the session is. Once all its windows are over it does not
    /// when nobody names the login, and then the active one is judged, which can be another.
    fn is_known(&mut self, nth: usize) -> bool {
        let mut known = self.known();
        known
            .session(&self.sessions[nth].id, self.clock.now())
            .is_some()
    }

    fn check(&mut self, nth: usize, model: usize) -> Result<(), String> {
        let is_busy = self.dice.is(15);
        let (exit, said) = self.gate(nth, model, is_busy);
        self.note(format!(
            "gate of s{nth} for {}{}: {} {said}",
            MODELS[model],
            if is_busy { ", nothing stored" } else { "" },
            exit.0
        ));
        let Some((login, _)) = self.sessions[nth].heard.filter(|_| self.off == 0) else {
            return Ok(());
        };
        let binds = |which: Which| match which {
            Which::Model(of) => of == model && self.named.contains(&of),
            _ => true,
        };
        let binding = |words: &BTreeMap<(usize, Which), Word>| -> Vec<(Which, i64)> {
            let its = words.iter().filter(|((of, _), _)| *of == login);
            let open = its.filter(|((_, which), word)| word.resets > self.now && binds(*which));
            open.map(|((_, which), word)| (*which, word.level))
                .collect()
        };
        let known = binding(&self.words);
        let is_full = known.iter().any(|(_, level)| *level >= FULL);
        if exit != PAUSE && is_full {
            return Err(format!("let go, with {known:?} of login {login}"));
        }
        self.done.stopped += u32::from(is_full);
        self.done.stopped_after += u32::from(is_full && self.was_off);
        let all = binding(&self.all_words);
        let is_roomy = !all.is_empty() && all.iter().all(|(_, level)| *level <= ROOMY);
        // It can be in doubt whose the session is, and then says so or names the login.
        let is_sure = said.contains("this login") && !said.contains("may be billing");
        if exit == PAUSE && is_sure && is_roomy && self.is_known(nth) {
            return Err(format!("paused, with {all:?} of login {login}"));
        }
        self.done.let_go += u32::from(is_roomy && exit == GO);
        Ok(())
    }

    fn step(&mut self) -> Result<(), String> {
        let pause = match self.dice.roll(10) {
            0 => self.dice.between(HOUR, 7 * HOUR),
            1..4 => self.dice.between(10 * MINUTE, HOUR),
            _ => self.dice.between(5 * SECOND, 8 * MINUTE),
        };
        self.pass(pause);
        let (nth, model) = (
            self.dice.pick(self.sessions.len()),
            self.dice.pick(MODELS.len()),
        );
        match self.dice.roll(100) {
            0..40 => self.ask(nth, model),
            40..50 => self.redraw(nth),
            50..58 => {
                let to = self.dice.pick(self.logins.len());
                self.sessions[nth].on = to;
                self.note(format!("s{nth} signs in to login {to}"));
            }
            58..62 if self.off == 0 => {
                let is_behind = self.dice.is(25);
                if is_behind {
                    // What a clock that is behind finds waiting looks as if one that was
                    // ahead wrote it. A daemon leaves nothing waiting.
                    self.gate(nth, model, false);
                }
                let off = self.dice.between(5 * MINUTE, 30 * HOUR);
                (self.off, self.was_off) = (if is_behind { -off } else { off }, true);
                self.pass(0);
                self.note("the clock is wrong".to_owned());
            }
            58..68 if self.off != 0 => {
                self.off = 0;
                self.pass(0);
                self.note("the clock is right".to_owned());
                let checked = self.check(nth, model);
                // Whoever else was writing takes in what waits. What nobody does before the
                // time that the clock had shown looks like any other (`core/docs/later.md`).
                self.gate(nth, model, false);
                return checked;
            }
            _ => return self.check(nth, model),
        }
        Ok(())
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.kept = None;
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn day(seed: u64) -> Result<Done, String> {
    let mut world = World::new(seed);
    for _ in 0..STEPS {
        let wrong = world.step();
        wrong.map_err(|what| format!("seed {seed}: {what}\n{}", world.log.join("\n")))?;
    }
    Ok(world.done)
}

/// What `each` makes of every seed: of `usual`, or of those that somebody asked for.
pub(super) fn of_seeds<T: Send>(usual: Range<u64>, each: fn(u64) -> T) -> Vec<T> {
    let given = std::env::var("PACER_SEEDS").ok();
    let given = given.and_then(|text| {
        let (from, to) = text.split_once("..")?;
        Some(from.parse().ok()?..to.parse().ok()?)
    });
    let seeds = given.unwrap_or(usual);
    thread::scope(|scope| {
        let parts = (0..THREADS).map(|part| {
            let mine = seeds.clone().filter(move |seed| seed % THREADS == part);
            scope.spawn(move || mine.map(each).collect::<Vec<_>>())
        });
        let parts: Vec<_> = parts.collect();
        let parts = parts.into_iter().flat_map(|it| it.join().unwrap());
        parts.collect()
    })
}

#[test]
fn nobody_is_let_go_at_a_full_limit() {
    let days = of_seeds(SEEDS, day);
    let count = days.len();
    let wrong: Vec<_> = days.iter().filter_map(|day| day.as_ref().err()).collect();
    // Those let go first, then the shortest.
    if let Some(first) = wrong
        .iter()
        .min_by_key(|it| (it.contains(": paused"), it.len()))
    {
        let all: Vec<_> = wrong.iter().filter_map(|it| it.lines().next()).collect();
        panic!(
            "{} of {count} days go wrong:\n{}\nThe shortest:\n{first}",
            wrong.len(),
            all.join("\n")
        );
    }
    let sum = |of: fn(&Done) -> u32| days.iter().flatten().map(of).sum::<u32>();
    let (stopped, after) = (sum(|it| it.stopped), sum(|it| it.stopped_after));
    let let_go = sum(|it| it.let_go);
    println!(
        "{count} days: stopped {stopped}, {after} of them after a wrong clock; let go {let_go}"
    );
    let enough = u32::try_from(count).unwrap() / 2;
    assert!(
        stopped.min(after).min(let_go) >= enough,
        "too little happens"
    );
}
