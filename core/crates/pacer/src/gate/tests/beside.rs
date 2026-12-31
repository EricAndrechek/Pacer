//! Random days of a session and up to two subagents of other models, who all ask `gate` with no
//! `--model`. Whoever is let go works on, and whoever is paused stops asking for a while. What the
//! session runs is told by the engine from the requests that are stored, a few seconds late.
//!
//! What has to hold is told from the history alone, by who asked and what that one runs: the
//! session's own thread is never let go at the own limit of its model once its request is stored, and
//! before that only where it was by the rule that this one replaced. A subagent is judged by that
//! model too, as nobody can tell that it is one that asks: it has to name its own (`SKILL.md`).

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;

use pacer_domain::gate::{Counts, Window};
use pacer_domain::{
    AccountId, Amount, Extras, Fact, LimitReading, LimitScope, ModelId, ProviderId, Request,
    RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs, WindowId, WindowKind, WriterId,
    Zone,
};
use pacer_engine::limits::{Asked, Owners};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Mark, Store, WriterRole};

use super::super::known::{DefaultLogin, Io, Known, Limits, Login, Session, SpareFolders, Trouble};
use super::super::{Env, Exit, GO, Task, answer};
use super::plain::{long_limit, short_limit};

/// How many days a usual run makes up. `PACER_SEEDS=1000..9000` is for others.
const SEEDS: std::ops::Range<u64> = 0..250;
const THREADS: u64 = 4;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const LONG: i64 = 5 * HOUR;
/// 2026-01-14T09:00:00Z.
const NINE: i64 = 1_768_381_200_000;
/// How long after it was made a request is stored, at the longest.
const LATE: i64 = 5 * SECOND;

const ACME: &str = "acme";
pub(super) const SESSION: &str = "s1";
/// The last has no limit of its own.
pub(super) const MODELS: [&str; 3] = ["claude-opus-5-5", "claude-fable-5-1", "claude-haiku-5-5"];
pub(super) const OWN: [&str; 2] = ["Opus", "Fable"];

pub(super) struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % sides
    }

    pub fn between(&mut self, from: i64, to: i64) -> i64 {
        from + self.roll((to - from) as u64) as i64
    }

    pub fn is(&mut self, percent: u64) -> bool {
        self.roll(100) < percent
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len() as u64) as usize]
    }
}

/// A limit that is full for a while: that of everything, or of one model by its place in
/// [`MODELS`].
struct Full {
    of: Option<usize>,
    from: i64,
    until: i64,
}

/// Its request, and what it asks after that.
#[derive(Clone, Copy)]
struct Turn {
    made: i64,
    stored: i64,
    gates: i64,
}

/// The first is the session's own thread.
struct Actor {
    model: usize,
    /// When it asks something again.
    next: i64,
    turn: Option<Turn>,
}

struct Day {
    now: i64,
    dice: Dice,
    actors: Vec<Actor>,
    full: Vec<Full>,
    store: MemoryStore,
    /// What is made and not stored yet.
    late: Vec<(i64, Fact)>,
    made: u32,
    /// Something tells Pacer of the limits with each request of the session.
    is_heard: bool,
}

type Shared = Rc<RefCell<Day>>;

impl Day {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let mut full = vec![];
        for of in [None, Some(0), Some(0), Some(1), Some(1)] {
            // What stops everybody tells nothing of who is stopped by a limit of its own.
            if dice.is(if of.is_none() { 15 } else { 60 }) {
                let from = dice.between(-HOUR, LONG);
                let until = from + dice.between(5 * MINUTE, 3 * HOUR);
                full.push(Full { of, from, until });
            }
        }
        let parent = dice.pick(&[0, 1, 2]);
        let mut others: Vec<_> = (0..MODELS.len()).filter(|model| *model != parent).collect();
        others.truncate(dice.roll(3) as usize);
        let mut begins = |model, from| Actor {
            model,
            next: from + dice.between(0, 20 * MINUTE),
            turn: None,
        };
        let parent = begins(parent, 0);
        // It is its request that starts the others.
        let started = parent.next + LATE;
        let others = others.into_iter().map(|model| begins(model, started));
        let others: Vec<_> = others.collect();
        let actors = [parent].into_iter().chain(others).collect();
        let is_heard = dice.is(70);
        Self {
            now: 0,
            dice,
            actors,
            full,
            store: MemoryStore::default(),
            late: vec![],
            made: 0,
            is_heard,
        }
    }

    fn is_full(&self, of: Option<usize>, at: i64) -> bool {
        let mut full = self.full.iter();
        full.any(|it| it.of == of && (it.from..it.until).contains(&at))
    }

    /// Everything that happens up to `to`, but for the gates.
    fn pass(&mut self, to: i64) {
        while let Some(nth) = self.next_to_ask(to) {
            let at = self.actors[nth].next;
            self.asks(nth, at);
        }
        self.now = to;
        let (due, late) = self.late.drain(..).partition(|(at, _)| *at <= to);
        self.late = late;
        let due: Vec<(i64, Fact)> = due;
        if due.is_empty() {
            return;
        }
        let batch = Batch {
            facts: due.into_iter().map(|(_, fact)| fact).collect(),
            ..Batch::default()
        };
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();
    }

    fn next_to_ask(&self, to: i64) -> Option<usize> {
        let idle = self.actors.iter().enumerate();
        let idle = idle.filter(|(_, actor)| actor.turn.is_none() && actor.next <= to);
        idle.min_by_key(|(_, actor)| actor.next).map(|(nth, _)| nth)
    }

    /// The request that a gate comes with, right away or after a tool that took its time.
    fn asks(&mut self, nth: usize, at: i64) {
        let stored = at + self.dice.between(0, LATE + 1);
        let took = self.dice.pick(&[
            2 * SECOND,
            2 * SECOND,
            10 * SECOND,
            14 * MINUTE,
            90 * MINUTE,
        ]);
        let gates = at + self.dice.between(0, took);
        self.made += 1;
        let model = MODELS[self.actors[nth].model];
        let request = request(self.store.id(), self.made, NINE + at, model, nth > 0);
        self.late.push((stored, request.into()));
        if self.is_heard {
            // That goes another way, which is quicker.
            let told = reading(self.store.id(), NINE + at);
            self.late.push((at, told.into()));
        }
        let turn = Turn {
            made: at,
            stored,
            gates,
        };
        self.actors[nth].turn = Some(turn);
    }

    fn windows(&self) -> Vec<Window> {
        let own = OWN.iter().enumerate();
        let own = own.map(|(of, name)| (format!("weekly_scoped|{name}|"), *name, Some(of)));
        let all = [(short_limit(), "", None), (long_limit(), "", None)];
        let all = all.into_iter().chain(own).enumerate();
        all.map(|(place, (id, model, of))| {
            // Of those of everything it is the short one that fills.
            let is_full = place != 1 && self.is_full(of, self.now);
            Window {
                account: ACME.to_owned(),
                id: id.clone(),
                label: id,
                counts: Counts::of(model),
                percent: if is_full { 99.0 } else { 20.0 },
                low_by: 0.0,
                refusing: false,
                resets_in: Some(4 * 3600),
                length_ms: LONG,
                half_hour: Some(0.0),
                ten_minutes: Some(0.0),
                read_ago: Some(1),
                read_every: 300,
                read_for: None,
                live: None,
            }
        })
        .collect()
    }
}

/// The request `nth` of the session, by its own thread or by a subagent (`is_aside`).
pub(super) fn request(
    writer: &WriterId,
    nth: u32,
    at: i64,
    model: &str,
    is_aside: bool,
) -> Request {
    let mut extras = Extras::default();
    if is_aside {
        let (name, value) = mark();
        extras.set(&agent(), name, value);
    }
    Request {
        provider: agent(),
        writer: writer.clone(),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id: RequestId::new(format!("r{nth}"), None),
        session: Some(SessionId::new(SESSION)),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new(model)),
        folder: Some("/w/acme".into()),
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            output: Some(5),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras,
    }
}

/// Only that the session was heard, and when: the levels are [`Known::limits`].
pub(super) fn reading(writer: &WriterId, at: i64) -> LimitReading {
    LimitReading {
        provider: agent(),
        writer: writer.clone(),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("plugin"),
        account: Some(AccountId::in_realm("acme.com", ACME)),
        linked: false,
        session: Some(SessionId::new(SESSION)),
        unheard: false,
        login: None,
        window: WindowId::new("day"),
        label: Some("d".into()),
        kind: WindowKind::Rolling,
        length_ms: Some(LONG),
        scope: LimitScope::Account,
        scope_of: None,
        scope_is_number: false,
        amount: Amount::share(0.2),
        step: Some(0.01),
        low_by: Some(0.01),
        starts: None,
        resets: Some(UtcMs(NINE + 2 * LONG)),
        at_end: vec![],
        refusing: Some(false),
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
}

pub(super) fn agent() -> ProviderId {
    ProviderId::new("agent-a")
}

/// What it says of a request that a subagent made.
pub(super) fn mark() -> Mark {
    ("aside", true.into())
}

/// Pacer with a daemon. `is_before`: as it was when nobody told a session from its subagents, nor
/// what it was last seen on.
struct Pacer {
    day: Shared,
    is_before: bool,
}

impl Known for Pacer {
    fn limits(&mut self, _now: UtcMs) -> Result<Limits, Trouble> {
        let logins = vec![Login {
            account: ACME.to_owned(),
            plan: String::new(),
            active: true,
            sessions: 1,
        }];
        let windows = self.day.borrow().windows();
        Ok(Limits { windows, logins })
    }

    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session> {
        let day = self.day.borrow();
        let owners = Owners::read(&day.store, &[], &agent(), now).unwrap();
        let marks = [mark()];
        let asked = Asked {
            views: &day.store,
            agent: &agent(),
            marks: if self.is_before { &[] } else { &marks },
            here: day.store.id(),
            now,
            switched_to: None,
            owners: &owners,
            began: None,
            has_own: false,
        };
        let mut session = asked.session(id).unwrap()?;
        if self.is_before {
            session.last_model = None;
        }
        Some(session)
    }

    fn default_login(&mut self, _now: UtcMs) -> Option<DefaultLogin> {
        Some(DefaultLogin {
            account: ACME.to_owned(),
            changed: UtcMs(NINE - 90 * HOUR),
        })
    }

    fn profile(&mut self, _folder: &str) -> Option<String> {
        None
    }

    fn spare_folders(&mut self, _id: Option<&str>, _now: UtcMs) -> Option<SpareFolders> {
        Some(SpareFolders::default())
    }

    fn nothing_read(&self) -> String {
        unreachable!("there are limits at every moment")
    }
}

struct Screen {
    day: Shared,
    out: String,
}

impl Io for Screen {
    fn out(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn err(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn now(&self) -> UtcMs {
        UtcMs(NINE + self.day.borrow().now)
    }

    fn sleep(&mut self, seconds: f64) {
        let mut day = self.day.borrow_mut();
        let to = day.now + (seconds * 1000.0) as i64;
        day.pass(to);
    }
}

/// How often it came to what this is about.
#[derive(Debug, Default, Clone, Copy)]
struct Done {
    gates: u32,
    /// Let go at the full limit of its own model, with its request stored.
    at_its_limit: u32,
    /// The same, where that was not stored yet, so that nothing tells of a model chosen since.
    not_told: u32,
    /// Paused with room in every limit of its own.
    for_nothing: u32,
}

impl Done {
    fn add(&mut self, more: Self) {
        self.gates += more.gates;
        self.at_its_limit += more.at_its_limit;
        self.not_told += more.not_told;
        self.for_nothing += more.for_nothing;
    }
}

/// Those of the session's own thread and those of its subagents, each by this rule and by the one
/// before.
type Came = [[Done; 2]; 2];

/// Runs `gate`. The rule of before looks for nothing, so no time passes for it.
fn gate(day: &Shared, home: &str, is_before: bool) -> (Exit, String) {
    let env = [("HOME", home), ("CLAUDE_CODE_SESSION_ID", SESSION)];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let mut io = Screen {
        day: day.clone(),
        out: String::new(),
    };
    let mut known = Pacer {
        day: day.clone(),
        is_before,
    };
    let mut words = lexopt::Parser::from_args(Vec::<String>::new());
    let env: Env = env.into_iter().collect();
    let exit = answer(
        Task::Gate,
        &mut words,
        &env,
        &mut io,
        &mut known,
        &Zone::utc(),
    );
    (exit, io.out)
}

fn play(seed: u64) -> Result<Came, String> {
    let homes = ["now", "before"].map(|which| {
        let name = format!("pacer-beside-{}-{seed}-{which}", std::process::id());
        std::env::temp_dir().join(name)
    });
    for home in &homes {
        fs::create_dir_all(home.join(".claude/pace")).unwrap();
    }
    let came = play_in(seed, &homes);
    for home in &homes {
        let _ = fs::remove_dir_all(home);
    }
    came
}

fn play_in(seed: u64, homes: &[PathBuf; 2]) -> Result<Came, String> {
    let day: Shared = Rc::new(RefCell::new(Day::new(seed)));
    let [home, home_before] = homes.each_ref().map(|home| home.to_str().unwrap());
    let mut done = Came::default();
    loop {
        // Whoever gates next, once whoever asks before that has asked.
        let (nth, turn) = {
            let mut day = day.borrow_mut();
            let asks = day.next_to_ask(i64::MAX).map(|nth| day.actors[nth].next);
            let actors = day.actors.iter().enumerate();
            let turns = actors.filter_map(|(nth, actor)| Some((nth, actor.turn?)));
            let gates = turns.min_by_key(|(_, turn)| turn.gates);
            match (asks, gates) {
                (Some(asks), gates) if gates.is_none_or(|(_, turn)| asks < turn.gates) => {
                    let to = asks.max(day.now);
                    day.pass(to);
                    continue;
                }
                (_, Some(gates)) => gates,
                (_, None) => unreachable!("somebody asks or gates"),
            }
        };
        let began = {
            let mut day = day.borrow_mut();
            let to = turn.gates.max(day.now);
            day.pass(to);
            day.now
        };
        if began > LONG {
            return Ok(done);
        }
        let model = day.borrow().actors[nth].model;
        let (exit_before, _) = gate(&day, home_before, true);
        let (exit, said) = gate(&day, home, false);
        let mut day = day.borrow_mut();
        let ended = day.now;

        let is_full = |of| [began, ended].map(|at| day.is_full(of, at));
        let [own, all] = [is_full(Some(model)), is_full(None)];
        let is_told = turn.stored <= ended;
        let into_it = [exit, exit_before].map(|exit| exit == GO && own == [true; 2]);
        let has_room = [own, all].concat().iter().all(|is_full| !is_full);
        let exits = [exit, exit_before].into_iter().zip(into_it);
        for ((exit, into_it), done) in exits.zip(&mut done[nth.min(1)]) {
            done.add(Done {
                gates: 1,
                at_its_limit: u32::from(into_it && is_told),
                not_told: u32::from(into_it && !is_told),
                for_nothing: u32::from(exit != GO && has_room),
            });
        }
        let [into_it, into_it_before] = into_it;
        if nth == 0 && into_it && (is_told || !into_it_before) {
            let (model, late) = (MODELS[model], turn.stored - turn.made);
            return Err(format!(
                "seed {seed}: {model} asked at {}+{late} and is let go at {began}..{ended}\n  {said}",
                turn.made
            ));
        }

        // Works on, or is quiet for long. Whoever is paused stops asking.
        let rest = match exit == GO && day.dice.is(80) {
            true => day.dice.between(5 * SECOND, 10 * MINUTE),
            false => day.dice.between(10 * MINUTE, 2 * HOUR),
        };
        let chosen = (nth == 0 && day.dice.is(15)).then(|| day.dice.pick(&[0, 1, 2]));
        let actor = &mut day.actors[nth];
        actor.turn = None;
        actor.next = ended + rest;
        actor.model = chosen.unwrap_or(actor.model);
    }
}

#[test]
fn no_session_is_let_go_at_the_own_limit_of_its_model() {
    let given = std::env::var("PACER_SEEDS").ok();
    let given = given.map(|seeds| {
        let (from, to) = seeds.split_once("..").unwrap();
        from.parse().unwrap()..to.parse().unwrap()
    });
    let seeds = given.unwrap_or(SEEDS);
    let days: Vec<_> = thread::scope(|scope| {
        let threads = (0..THREADS).map(|nth| {
            let seeds = seeds.clone().skip(nth as usize).step_by(THREADS as usize);
            scope.spawn(move || seeds.map(play).collect::<Vec<_>>())
        });
        let threads: Vec<_> = threads.collect();
        threads
            .into_iter()
            .flat_map(|it| it.join().unwrap())
            .collect()
    });
    let wrong: Vec<_> = days.iter().filter_map(|day| day.as_ref().err()).collect();
    let some = wrong.iter().take(10).map(|it| it.as_str());
    let some: Vec<_> = some.collect();
    assert!(
        wrong.is_empty(),
        "{} of {} days\n{}",
        wrong.len(),
        days.len(),
        some.join("\n")
    );

    let mut all = Came::default();
    for day in days.iter().flatten() {
        let each = all.as_flattened_mut().iter_mut().zip(day.as_flattened());
        each.for_each(|(all, day)| all.add(*day));
    }
    let [[session, session_before], [subagents, subagents_before]] = all;
    println!(
        "{} days\nthe session: {session:?}\nbefore: {session_before:?}",
        days.len()
    );
    println!("its subagents: {subagents:?}\nbefore: {subagents_before:?}");
    // Or it would be about nothing.
    assert!(session_before.at_its_limit > 0);
    assert!(session_before.for_nothing > 2 * session.for_nothing);
}
