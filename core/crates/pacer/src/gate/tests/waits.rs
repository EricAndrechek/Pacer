//! Random days of a session that waits, with no `--model`, while its person types, changes its
//! model, and its subagents of other models go on. Each wait is played twice from the same file and
//! through the same day: as it goes by the model that the session's own thread asked last
//! (`own.rs`), and as it went before by what it found at its start.
//!
//! What was right is told from the day alone: when each limit was full, which model the person had
//! chosen, and which of its requests was stored by then. No rule of the engine or of the gate is
//! asked. Whoever is stopped by a limit asks nothing that is stored, but its person can type.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::thread;

use pacer_domain::gate::{Counts, Unread, Window};
use pacer_domain::{Fact, UtcMs, Zone};
use pacer_engine::limits::{Asked, Owners};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Store, WriterRole};

use super::super::file::{Contents, StateFile};
use super::super::known::{DefaultLogin, Io, Known, Limits, Login, Session, SpareFolders, Trouble};
use super::super::{Env, Exit, GO, ORPHANED, PAUSE, TOO_FAR, Task, answer, session_tag};
use super::beside::{Dice, MODELS, OWN, SESSION, agent, mark, reading, request};
use super::plain::{long_limit, short_limit};

/// How many days a usual run makes up. `PACER_SEEDS=1000..9000` is for others.
const SEEDS: std::ops::Range<u64> = 0..100;
const THREADS: u64 = 4;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
/// The wait begins at 0, and whoever started it is gone then.
const END: i64 = 6 * HOUR;
/// 2026-01-14T09:00:00Z.
const NINE: i64 = 1_768_381_200_000;
const LOGINS: [&str; 2] = ["acme", "globex"];

/// How a wait is asked.
const WAYS: [&[&str]; 3] = [&[], &["--until-pause"], &["--through-next-pause"]];

/// One cycle of a limit, and from when on it is full.
struct Cycle {
    from: i64,
    until: i64,
    full: Option<i64>,
}

/// A request, by the place of its model in [`MODELS`].
struct Made {
    at: i64,
    stored: i64,
    model: usize,
    is_aside: bool,
    /// Something tells Pacer of the limits with it, which goes another way and is quicker.
    is_heard: bool,
}

struct Day {
    dice: Dice,
    /// Of each login: that of every model, and those of the first two.
    limits: [[Vec<Cycle>; 3]; 2],
    /// When the login changes, and when the limits of the new one are known.
    moves: Option<(i64, i64)>,
    /// No daemon runs then, and where it says so nobody can read the store either.
    down: Vec<(i64, i64, bool)>,
    /// The model of the session's own thread, from when on.
    chosen: Vec<(i64, usize)>,
    /// What a stored request of its own tells of that, from when on.
    told: Vec<(i64, usize)>,
    made: Vec<Made>,
}

impl Day {
    /// `works`: the session goes on by itself beside the wait, as it does beside an armed one.
    fn new(seed: u64, works: bool) -> Self {
        let mut dice = Dice(seed);
        let limits = [(20, 65), (10, 35)].map(|(all, own)| {
            [all, own, own].map(|often| {
                let mut cycles = vec![];
                let mut from = -5 * HOUR - dice.between(0, 5 * HOUR);
                while from < 2 * END {
                    let until = from + dice.between(HOUR, 9 * HOUR);
                    let full = dice.is(often).then(|| dice.between(from, until));
                    cycles.push(Cycle { from, until, full });
                    from = until;
                }
                cycles
            })
        });
        let moves = dice.is(35).then(|| {
            let at = dice.between(-HOUR, END);
            (at, at + dice.between(0, MINUTE))
        });
        let mut down: Vec<_> = (0..dice.roll(4))
            .map(|_| {
                let from = dice.between(-MINUTE, END);
                (
                    from,
                    from + dice.between(5 * SECOND, 5 * MINUTE),
                    dice.is(40),
                )
            })
            .collect();
        down.sort_unstable();
        let first = dice.roll(3) as usize;
        let mut day = Self {
            dice,
            limits,
            moves,
            down,
            chosen: vec![(i64::MIN, first)],
            told: vec![],
            made: vec![],
        };
        // Its own thread, up to the wait or to a while before. The wait can be the first it does.
        if day.dice.is(90) {
            let quiet = day.dice.pick(&[SECOND, 10 * MINUTE, 2 * HOUR]);
            let from = -day.dice.between(quiet, 5 * HOUR);
            day.own_thread(from, -quiet, true);
        }
        // The request that starts the wait, unless somebody else does.
        if day.dice.is(85) {
            let at = -day.dice.between(0, 4 * SECOND);
            if day.dice.is(60) {
                let model = day.dice.roll(3) as usize;
                day.chosen.push((at, model));
            }
            day.asks(at);
        }
        let begins = day.dice.pick(&[MINUTE, HOUR, 5 * HOUR]);
        let from = day.dice.between(5 * SECOND, begins);
        day.own_thread(from, END, works);
        for _ in 0..day.dice.roll(3) {
            day.subagent();
        }
        day.made.sort_by_key(|it| it.stored);
        let mut last = i64::MIN;
        for own in day.made.iter().filter(|it| !it.is_aside) {
            // One that was made before another can be stored after it.
            if own.at >= last {
                last = own.at;
                day.told.push((own.stored, own.model));
            }
        }
        day
    }

    /// Asks from time to time, more than once in a turn. Without `works` only what its person
    /// types starts one.
    fn own_thread(&mut self, from: i64, until: i64, works: bool) {
        let mut at = from;
        while at < until {
            if self.dice.is(25) {
                let model = self.dice.roll(3) as usize;
                // Sometimes long before it asks anything.
                let ago = self.dice.pick(&[SECOND, 10 * SECOND, 10 * MINUTE]);
                let last = self.chosen.last().map_or(i64::MIN, |(at, _)| *at);
                let chosen = (at - self.dice.between(0, ago)).max(last);
                self.chosen.push((chosen, model));
            }
            let mut goes_on = true;
            while goes_on && at < until {
                goes_on = self.asks(at) && self.dice.is(75);
                at += self.dice.between(5 * SECOND, 90 * SECOND);
            }
            let is_soon = works && self.dice.is(70);
            let most = if is_soon { 4 * MINUTE } else { 3 * HOUR };
            at += self.dice.between(5 * SECOND, most);
        }
    }

    /// Whether the provider takes it. What it refuses is in no transcript as a request.
    fn asks(&mut self, at: i64) -> bool {
        let model = self.chosen_at(at);
        self.request(at, model, false)
    }

    fn request(&mut self, at: i64, model: usize, is_aside: bool) -> bool {
        if self.is_stopped(model, at) {
            return false;
        }
        let late = self
            .dice
            .pick(&[SECOND, 5 * SECOND, 5 * SECOND, 5 * SECOND, MINUTE]);
        let stored = at + self.dice.between(0, late);
        let down = self
            .down
            .iter()
            .find(|(from, to, _)| (*from..*to).contains(&stored));
        let stored = down.map_or(stored, |(_, up, _)| up + SECOND);
        self.made.push(Made {
            at,
            stored,
            model,
            is_aside,
            is_heard: self.dice.is(70),
        });
        true
    }

    /// Works for a while, from a request of the session on, until its own model is stopped.
    fn subagent(&mut self) {
        let own: Vec<i64> = self
            .made
            .iter()
            .filter(|it| !it.is_aside)
            .map(|it| it.stored)
            .collect();
        if own.is_empty() {
            return;
        }
        let model = self.dice.roll(3) as usize;
        for _ in 0..=self.dice.roll(3) {
            let mut at = self.dice.pick(&own);
            let until = at + self.dice.between(MINUTE, 4 * HOUR);
            while at < until && self.request(at, model, true) {
                at += self.dice.between(5 * SECOND, 6 * MINUTE);
            }
        }
    }

    fn chosen_at(&self, at: i64) -> usize {
        at_last(&self.chosen, at).unwrap()
    }

    /// The model of its own last request that is stored by `at`.
    fn told_at(&self, at: i64) -> Option<usize> {
        at_last(&self.told, at)
    }

    /// Whether its last request is of `model` and is stored in time, so that who looks for it finds it.
    fn is_coming(&self, model: usize, at: i64) -> bool {
        let own = self.made.iter().filter(|it| !it.is_aside && it.at <= at);
        let last = own.max_by_key(|it| it.at);
        last.is_some_and(|it| it.model == model && it.stored <= it.at + 5 * SECOND)
    }

    fn login_at(&self, at: i64) -> usize {
        usize::from(self.moves.is_some_and(|(moves, _)| at >= moves))
    }

    fn cycle(&self, login: usize, limit: usize, at: i64) -> &Cycle {
        let mut cycles = self.limits[login][limit].iter();
        cycles.find(|it| (it.from..it.until).contains(&at)).unwrap()
    }

    fn is_full(&self, login: usize, limit: usize, at: i64) -> bool {
        self.cycle(login, limit, at)
            .full
            .is_some_and(|full| at >= full)
    }

    /// Whether a limit stops work of `model`.
    fn is_stopped(&self, model: usize, at: i64) -> bool {
        let login = self.login_at(at);
        self.is_full(login, 0, at) || (model < 2 && self.is_full(login, model + 1, at))
    }

    fn down_at(&self, at: i64) -> Option<bool> {
        let mut down = self.down.iter();
        let it = down.find(|(from, to, _)| (*from..*to).contains(&at));
        it.map(|(_, _, is_silent)| *is_silent)
    }

    /// Whether a wait can know the limits: somebody answers, and they are of the login of now.
    fn is_known(&self, at: i64) -> bool {
        let lags = |(moves, seen): (i64, i64)| (moves..seen).contains(&at);
        self.down_at(at).is_none() && !self.moves.is_some_and(lags)
    }

    fn windows(&self, at: i64) -> Vec<Window> {
        let is_known =
            |login: &usize| *login == 0 || self.moves.is_some_and(|(_, seen)| at >= seen);
        let all = (0..2).filter(is_known).flat_map(|login| {
            let ids = [(short_limit(), ""), (long_limit(), "")].into_iter();
            let own = OWN.map(|name| (format!("weekly_scoped|{name}|"), name));
            let limits = [Some(0), None, Some(1), Some(2)];
            let ids = ids.chain(own).zip(limits);
            ids.map(move |((id, model), limit)| (login, id, model, limit))
        });
        all.map(|(login, id, model, limit)| {
            let left = limit.map(|limit| self.cycle(login, limit, at).until - at);
            let left = left.unwrap_or(40 * HOUR);
            let is_full = limit.is_some_and(|limit| self.is_full(login, limit, at));
            Window {
                account: LOGINS[login].to_owned(),
                id: id.clone(),
                label: id,
                counts: Counts::of(model),
                percent: if is_full { 99.0 } else { 20.0 },
                low_by: 0.0,
                refusing: false,
                resets_in: Some((left + 999) / 1000),
                length_ms: 9 * HOUR,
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

fn at_last(of: &[(i64, usize)], at: i64) -> Option<usize> {
    let before = of.partition_point(|(from, _)| *from <= at);
    Some(of.get(before.checked_sub(1)?)?.1)
}

/// One wait through a day.
struct Play<'a> {
    day: &'a Day,
    now: i64,
    store: MemoryStore,
    /// How many of the requests are stored.
    stored: usize,
    /// By the rule of before: nobody says which model its own thread asked last.
    is_before: bool,
    /// The session's file as the wait found it, and when it rested with a pause of its own there.
    found: Option<String>,
    paused: Vec<i64>,
}

type Shared<'a> = Rc<RefCell<Play<'a>>>;

impl Play<'_> {
    fn pass(&mut self, to: i64) {
        self.now = to;
        let day = self.day;
        let mut facts: Vec<Fact> = vec![];
        while let Some(it) = day.made.get(self.stored).filter(|it| it.stored <= to) {
            let nth = u32::try_from(self.stored).unwrap();
            let id = self.store.id();
            facts.push(request(id, nth, NINE + it.at, MODELS[it.model], it.is_aside).into());
            if it.is_heard {
                facts.push(reading(id, NINE + it.at).into());
            }
            self.stored += 1;
        }
        if !facts.is_empty() {
            let batch = Batch {
                facts,
                ..Batch::default()
            };
            let mut ledger = self.store.writer(WriterRole::Command).unwrap();
            ledger.apply(batch, &FlatRules::default()).unwrap();
        }
    }
}

struct Pacer<'a>(Shared<'a>);

impl Known for Pacer<'_> {
    fn limits(&mut self, _now: UtcMs) -> Result<Limits, Trouble> {
        let play = self.0.borrow();
        let (day, now) = (play.day, play.now);
        if day.down_at(now) == Some(true) {
            return Err(Trouble {
                kind: Unread::Silent,
                words: "pace: nobody answers.".to_owned(),
                passes: false,
            });
        }
        let is_moved = day.moves.is_some_and(|(_, seen)| now >= seen);
        let login = |nth: usize| Login {
            account: LOGINS[nth].to_owned(),
            plan: String::new(),
            active: nth == usize::from(is_moved),
            sessions: 1,
        };
        Ok(Limits {
            windows: day.windows(now),
            logins: vec![login(0), login(1)],
        })
    }

    fn session(&mut self, id: &str, now: UtcMs) -> Option<Session> {
        let play = self.0.borrow();
        let store = &play.store;
        let owners = Owners::read(store, &[], &agent(), now).unwrap();
        let asked = Asked {
            views: store,
            agent: &agent(),
            marks: &[mark()],
            here: store.id(),
            now,
            switched_to: None,
            owners: &owners,
            began: None,
            has_own: false,
        };
        let mut its = asked.session(id).unwrap()?;
        if play.is_before {
            its.own_model = None;
        }
        // As the command has it from the store with no daemon beside it.
        if play.day.down_at(play.now).is_some() {
            (its.last_model, its.own_model) = (None, None);
        }
        // It is on the login that the computer is on.
        Some(Session {
            models: its.models,
            last_model: its.last_model,
            own_model: its.own_model,
            ..Session::default()
        })
    }

    fn default_login(&mut self, _now: UtcMs) -> Option<DefaultLogin> {
        let play = self.0.borrow();
        let moved = play.day.moves.filter(|(moves, _)| play.now >= *moves);
        Some(DefaultLogin {
            account: LOGINS[usize::from(moved.is_some())].to_owned(),
            changed: UtcMs(NINE + moved.map_or(-90 * HOUR, |(moves, _)| moves)),
        })
    }

    fn profile(&mut self, _folder: &str) -> Option<String> {
        None
    }

    fn spare_folders(&mut self, _id: Option<&str>, _now: UtcMs) -> Option<SpareFolders> {
        Some(SpareFolders::default())
    }

    fn stores_requests(&self) -> bool {
        let play = self.0.borrow();
        !play.is_before && play.day.down_at(play.now).is_none()
    }

    fn nothing_read(&self) -> String {
        unreachable!("there are limits at every moment")
    }
}

struct Screen<'a> {
    play: Shared<'a>,
    file: StateFile,
    out: String,
}

impl Io for Screen<'_> {
    fn out(&mut self, text: &str) {
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn err(&mut self, text: &str) {
        self.out(text);
    }

    fn now(&self) -> UtcMs {
        UtcMs(NINE + self.play.borrow().now)
    }

    fn sleep(&mut self, seconds: f64) {
        let mut play = self.play.borrow_mut();
        let to = play.now + (seconds * 1000.0) as i64;
        play.pass(to);
    }

    fn rest(&mut self, seconds: i64, or_at: Option<UtcMs>, _known: &mut dyn Known) {
        let mut play = self.play.borrow_mut();
        let is_paused = |all: Contents| all.latest().text("status") == "paused";
        if fs::read_to_string(&self.file.path).ok() != play.found
            && self.file.read().is_some_and(is_paused)
        {
            let now = play.now;
            play.paused.push(now);
        }
        let to = play.now + seconds * 1000;
        let reset = or_at.map(|UtcMs(at)| at - NINE).filter(|at| *at > play.now);
        play.pass(reset.map_or(to, |at| at.min(to)));
    }

    fn parent(&self) -> Option<u32> {
        (self.play.borrow().now < END).then_some(1)
    }
}

/// What became of one wait.
struct Came {
    exit: Exit,
    ended: i64,
    said: String,
    paused: Vec<i64>,
}

/// A gate a moment before, where the day has one, and then the wait.
fn play(
    day: &Day,
    before: Option<i64>,
    way: &[&str],
    interval: i64,
    home: &Path,
    is_before: bool,
) -> Came {
    let _ = fs::remove_dir_all(home);
    fs::create_dir_all(home.join(".claude/pace")).unwrap();
    let env = [
        ("HOME", home.to_str().unwrap()),
        ("CLAUDE_CODE_SESSION_ID", SESSION),
    ];
    let env = env.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let env: Env = env.into_iter().collect();
    let play: Shared = Rc::new(RefCell::new(Play {
        day,
        now: 0,
        store: MemoryStore::default(),
        stored: 0,
        is_before,
        found: None,
        paused: vec![],
    }));
    let tag = session_tag(Some(SESSION)).unwrap();
    let file = home.join(format!(".claude/pace/state-session-{tag}.json"));
    let run = |task: Task, words: Vec<String>| {
        let mut io = Screen {
            play: play.clone(),
            file: StateFile {
                path: file.clone(),
                of_session: false,
            },
            out: String::new(),
        };
        let mut words = lexopt::Parser::from_args(words);
        let mut known = Pacer(play.clone());
        let exit = answer(task, &mut words, &env, &mut io, &mut known, &Zone::utc());
        (exit, io.out)
    };
    if let Some(ago) = before {
        play.borrow_mut().pass(-ago);
        run(Task::Gate, vec![]);
    }
    let from = play.borrow().now.max(0);
    play.borrow_mut().pass(from);
    play.borrow_mut().found = fs::read_to_string(&file).ok();
    let words = ["--end-with-parent", "--interval", &interval.to_string()];
    let words = words.iter().chain(way).map(|word| (*word).to_owned());
    let (exit, said) = run(Task::Wait, words.collect());
    let ended = play.borrow().now;
    let paused = std::mem::take(&mut play.borrow_mut().paused);
    Came {
        exit,
        ended,
        said,
        paused,
    }
}

/// Its person has chosen another model, and no request of that is stored yet: nobody can know. By
/// every limit, as a wait went where its session was quiet, some of these came out right by chance.
const UNTOLD_PAUSE: &str = "a wrong pause, model not told";
const UNTOLD_RESUME: &str = "a wrong resume, model not told";

/// What can be wrong with a wait, and by how much: in milliseconds, or 1.
type Wrong = BTreeMap<&'static str, i64>;

/// What was wrong with a wait in the way of that place in [`WAYS`].
fn judged(day: &Day, way: usize, interval: i64, came: &Came) -> Wrong {
    let mut wrong = Wrong::new();
    let ended = came.ended;
    let chosen = day.chosen_at(ended);
    let is_told = day.told_at(ended) == Some(chosen) || day.is_coming(chosen, ended);
    let is_stopped = day.is_stopped(chosen, ended);
    let mut put = |what, how_much| wrong.insert(what, how_much);
    // By the model that its person chose, and by the one that its last stored request tells.
    let is_all = |at: i64, stopped: bool| {
        // Where no request tells one, every limit counts.
        let mut models = match day.told_at(at) {
            Some(told) => vec![told],
            None => (0..MODELS.len()).collect(),
        };
        models.push(day.chosen_at(at));
        models
            .iter()
            .all(|model| day.is_stopped(*model, at) == stopped)
    };
    // From when on that was so for long enough to be seen.
    let slack = interval + 12;
    let first = |from: i64, stopped: bool| {
        let mut since = None;
        (from..=ended / SECOND).find_map(|at| {
            let is_so = is_all(at * SECOND, stopped) && day.is_known(at * SECOND);
            since = since.or(Some(at)).filter(|_| is_so);
            since.filter(|since| at - since > slack)
        })
    };
    let due = match way {
        0 => first(0, false),
        1 => first(0, true),
        _ => first(0, true).and_then(|paused| first(paused, false)),
    };
    if let Some(due) = due {
        // Up to that long is in time, and 0 or less.
        put("late", ended - (due + slack) * SECOND);
    }
    let is_free = |at: i64| {
        (at - slack..=at).all(|at| is_all(at * SECOND, false) && day.is_known(at * SECOND))
    };
    let is_wrong = |at: &&i64| **at > slack * SECOND && is_free(**at / SECOND);
    if came.paused.iter().filter(is_wrong).count() > 0 {
        put("a wrong pause on file", 1);
    }
    let was_stopped = || (0..=ended / SECOND).any(|at| !is_all(at * SECOND, false));
    match (way, came.exit) {
        (1, PAUSE) if !is_stopped && is_told => {
            put("a wrong pause", 1);
        }
        (1, PAUSE) if !is_stopped => {
            put(UNTOLD_PAUSE, 1);
        }
        (1, PAUSE | GO) | (_, ORPHANED) => {}
        (_, GO) if is_stopped && is_told => {
            put("a wrong resume", 1);
        }
        (_, GO) if is_stopped => {
            put(UNTOLD_RESUME, 1);
        }
        (2, GO) if !was_stopped() => {
            put("woken for nothing", 1);
        }
        (_, TOO_FAR) if !is_stopped && is_told => {
            put("given up with room", 1);
        }
        (_, GO | TOO_FAR) => {}
        _ => {
            put("no answer", 1);
        }
    }
    wrong
}

/// Of each way: how often each thing was wrong before and now, and where it is worse now.
type Table = BTreeMap<(usize, &'static str), [u32; 3]>;

fn played(seed: u64, table: &mut Table, worse: &mut Vec<String>) {
    let home = format!("pacer-waits-{}-{seed}", std::process::id());
    let home = std::env::temp_dir().join(home);
    for (way, words) in WAYS.iter().enumerate() {
        let mut day = Day::new(seed, way != 0);
        let interval = day.dice.pick(&[60, 120, 300]);
        let before = day
            .dice
            .is(50)
            .then(|| day.dice.between(SECOND, 30 * SECOND));
        let [was, is] = [true, false].map(|is_before| {
            let came = play(&day, before, words, interval, &home, is_before);
            (judged(&day, way, interval, &came), came)
        });
        table.entry((way, "")).or_default()[0] += 1;
        for (place, (wrong, _)) in [&was, &is].into_iter().enumerate() {
            for (what, _) in wrong.iter().filter(|(_, much)| **much > 0) {
                table.entry((way, what)).or_default()[place] += 1;
            }
        }
        for (what, much) in &is.0 {
            let before = was.0.get(what).copied().unwrap_or(0);
            if *much > 0 && (*much > before + 12 * SECOND || *much == 1 && before == 0) {
                table.entry((way, what)).or_default()[2] += 1;
                if [UNTOLD_PAUSE, UNTOLD_RESUME].contains(what) {
                    continue;
                }
                worse.push(format!(
                    "seed {seed} {words:?} every {interval}: {what} by {much} ({before} before)\n  \
                     was {:?} at {}: {}\n  is {:?} at {}: {}",
                    was.1.exit, was.1.ended, was.1.said, is.1.exit, is.1.ended, is.1.said
                ));
            }
        }
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_wait_is_never_worse_than_by_the_model_of_its_start() {
    let given = std::env::var("PACER_SEEDS").ok();
    let given = given.map(|seeds| {
        let (from, to) = seeds.split_once("..").unwrap();
        from.parse().unwrap()..to.parse().unwrap()
    });
    let seeds = given.unwrap_or(SEEDS);
    let (mut table, mut worse) = (Table::new(), vec![]);
    thread::scope(|scope| {
        let threads = (0..THREADS).map(|nth| {
            let seeds = seeds.clone().skip(nth as usize).step_by(THREADS as usize);
            scope.spawn(move || {
                let (mut table, mut worse) = (Table::new(), vec![]);
                seeds.for_each(|seed| played(seed, &mut table, &mut worse));
                (table, worse)
            })
        });
        let threads: Vec<_> = threads.collect();
        for thread in threads {
            let (its, more) = thread.join().unwrap();
            worse.extend(more);
            for (key, counts) in its {
                let all = table.entry(key).or_default();
                all.iter_mut()
                    .zip(counts)
                    .for_each(|(all, more)| *all += more);
            }
        }
    });
    for ((way, what), [was, is, is_worse]) in &table {
        match *what {
            "" => println!("{:?}: {was} waits", WAYS[*way]),
            what => println!("  {what}: {was} before, {is} now, {is_worse} of them worse"),
        }
    }
    let some: Vec<_> = worse.iter().take(6).map(String::as_str).collect();
    assert!(
        worse.is_empty(),
        "{} are worse\n{}",
        worse.len(),
        some.join("\n")
    );
}
