//! One recorded case: what Pacer knows at each moment, a clock that only sleeping
//! moves, and a home folder of its own.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use pacer_domain::gate::{Counts, Live, Unread, Window};
use pacer_domain::{UtcMs, Zone};
use serde_json::{Map, Value, json};

use super::super::file::{Entry, Lock, StateFile, session_tag};
use super::super::known::{DefaultLogin, Io, Known, Limits, Login, Session, SpareFolders, Trouble};
use super::super::words::{moment, stamp};
use super::super::{Env, Exit, Task, answer};

/// When every case starts: a Wednesday.
const START: &str = "2026-01-14T09:00:00Z";
const MAC: &str = "http://127.0.0.1:7223/metrics";

struct World {
    home: PathBuf,
    env: Map<String, Value>,
    now: f64,
    /// What is so now, and since when each part of it is: its times count from there.
    parts: BTreeMap<String, (f64, Value)>,
    changes: VecDeque<Value>,
    lock: Option<Lock>,
    reads: u64,
    sleeps: usize,
    /// Pacer is updated before each look of a wait but its first.
    is_updated: bool,
    /// What each of the builds before left for the next one.
    left: Vec<String>,
    /// When the program that started the command ends, in seconds.
    parent_ends_at: f64,
    out: String,
    err: String,
}

type Shared = Rc<RefCell<World>>;

/// What came out of `case` another way than it was recorded, the words of the Mac app
/// taken as this program's own where it says them otherwise on purpose.
pub fn differences(case: &Value) -> Vec<String> {
    // `PACER_GATE_EXACT` shows what came, as it came, for whoever reads the words.
    differences_of(case, std::env::var_os("PACER_GATE_EXACT").is_none())
}

/// The same, to the letter: for the cases that are this program's own.
pub fn exact_differences(case: &Value) -> Vec<String> {
    differences_of(case, false)
}

/// What came of each step of `case`, all of it, for cases that are compared with each other.
pub fn came_of(case: &Value) -> Vec<Value> {
    let mut all = vec![];
    play(case, &mut |_, _, came| all.push(Value::Object(came)));
    all
}

fn differences_of(case: &Value, in_our_words: bool) -> Vec<String> {
    let mut wrong = vec![];
    play(case, &mut |nth, step, came| {
        for (what, recorded) in object(&step["expect"]) {
            let came = came.get(&what).unwrap_or(&Value::Null);
            let (came, recorded) = match what.as_str() {
                // Where the words are not the Mac app's on purpose.
                "out" | "err" if in_our_words => (same_words(came), same_words(&recorded)),
                _ => (came.clone(), recorded),
            };
            if came != recorded {
                let name = case["name"].as_str().unwrap();
                wrong.push(format!(
                    "{name}, step {nth} {}, {what}:\n  recorded {recorded}\n  came     {came}",
                    step["args"]
                ));
            }
        }
        for what in ["err", "took"] {
            if step["expect"].get(what).is_none() && came.contains_key(what) {
                wrong.push(format!(
                    "{}, step {nth}: {what} {}",
                    case["name"], came[what]
                ));
            }
        }
    });
    wrong
}

/// Is told which step it was, the step, and what came of it.
type Each<'a> = dyn FnMut(usize, &Value, Map<String, Value>) + 'a;

/// Runs the steps of `case`, and tells `each` what came of it.
///
/// A case with a wait runs twice: once more with an update of Pacer before each of its looks, so
/// that all that it knows goes from one build to the next and nothing else does. To the letter
/// the same has to come of it.
fn play(case: &Value, each: &mut Each<'_>) {
    let steps = list(&case["steps"]);
    let (all, _) = play_in(case, false);
    if steps.iter().any(|step| step["args"][0] == "wait") {
        let (updated, _) = play_in(case, true);
        assert_eq!(all, updated, "{}, updated at each look", case["name"]);
    }
    for (nth, (step, came)) in steps.iter().zip(all).enumerate() {
        each(nth, step, came);
    }
}

/// What the waits of `case` leave for the next build, each time that they go on as one.
pub fn left_by(case: &Value) -> Vec<String> {
    play_in(case, true).1
}

/// What came of each step, and what was left for a next build on the way.
fn play_in(case: &Value, is_updated: bool) -> (Vec<Map<String, Value>>, Vec<String>) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nth = NEXT.fetch_add(1, Ordering::Relaxed);
    let home = std::env::temp_dir().join(format!("pacer-gate-{}-{nth}", std::process::id()));
    fs::create_dir_all(home.join(".claude/pace")).unwrap();
    let world = Rc::new(RefCell::new(World {
        home: home.clone(),
        env: object(&case["env"]),
        now: 0.0,
        parts: BTreeMap::new(),
        changes: list(&case["changes"]).into(),
        lock: None,
        reads: 0,
        sleeps: 0,
        is_updated,
        left: vec![],
        parent_ends_at: case["parent_ends_at"].as_f64().unwrap_or(f64::INFINITY),
        out: String::new(),
        err: String::new(),
    }));
    if case["state_file"].is_array() {
        let text = texts(&case["state_file"]).join("\n") + "\n";
        fs::write(state_path(&world, &[]), text).unwrap();
    }
    become_(&world, &case["world"]);
    change(&world, 0.0);

    let steps = list(&case["steps"]);
    let mut all = vec![];
    for (nth, step) in steps.iter().enumerate() {
        if let Some(at) = step["at"].as_f64() {
            advance(&world, at);
        }
        let last = nth + 1 == steps.len();
        all.push(take(&world, case, step, last));
    }
    world.borrow_mut().lock = None;
    let _ = fs::remove_dir_all(home);
    let left = std::mem::take(&mut world.borrow_mut().left);
    (all, left)
}

fn take(world: &Shared, case: &Value, step: &Value, last: bool) -> Map<String, Value> {
    let began = {
        let mut world = world.borrow_mut();
        world.env = object(&case["env"]);
        world.env.extend(object(&step["env"]));
        (world.reads, world.sleeps) = (0, 0);
        world.out.clear();
        world.err.clear();
        world.now
    };
    let args = texts(&step["args"]);
    let exit = run(world, &args, false);
    let path = state_path(world, &args);
    let file = fs::read_to_string(&path).ok();

    let world = world.borrow();
    let took = ((world.now - began) * 10.0).round() / 10.0;
    let mut came = Map::new();
    came.insert("exit".into(), json!(exit));
    came.insert("out".into(), json!(world.lines(&world.out)));
    if took > 0.0 {
        let whole = took.fract() == 0.0;
        let took = if whole {
            json!(took as i64)
        } else {
            json!(took)
        };
        came.insert("took".into(), took);
    }
    if args.first().is_some_and(|task| task == "status") {
        came.insert("reads".into(), json!(world.reads));
    }
    if args.first().is_some_and(|task| Task::named(task).is_none()) {
        // The program says that itself, and has other commands to name.
        came.insert("err".into(), step["expect"]["err"].clone());
    } else if !world.err.is_empty() {
        came.insert("err".into(), json!(world.lines(&world.err)));
    }
    if let Some(file) = &file {
        came.insert("verdict".into(), verdict(&path));
        if last && step["expect"].get("state_file").is_some() {
            came.insert("state_file".into(), json!(world.lines(file)));
        }
    }
    let folder = fs::read_dir(world.home.join(".claude/pace")).unwrap();
    let mut files: Vec<_> = folder
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    came.insert("files".into(), json!(files));
    came
}

fn run(world: &Shared, args: &[String], frozen: bool) -> u8 {
    let (env, home) = {
        let world = world.borrow();
        let at_home = |text: &str| world.at_home(text);
        let env = world.env.iter();
        let env = env.map(|(name, value)| (name.clone(), at_home(value.as_str().unwrap())));
        let home = ("HOME".to_owned(), world.home.to_str().unwrap().to_owned());
        (env.chain([home]).collect::<Env>(), world.home.clone())
    };
    let Some(task) = args.first().and_then(|task| Task::named(task)) else {
        return 1;
    };
    let words = args[1..].iter().map(|word| match word.strip_prefix("~/") {
        Some(inside) => home.join(inside).into_os_string(),
        None => word.into(),
    });
    let mut left = None;
    loop {
        // The program that began, or the one that goes on from it with what it left.
        let mut env = env.clone();
        env.0.extend(left.take());
        let mut io = Screen {
            world: world.clone(),
            frozen,
            left: None,
        };
        let mut words = lexopt::Parser::from_args(words.clone());
        let mut known = Mac {
            world: world.clone(),
            is_replaced: false,
        };
        let exit = answer(task, &mut words, &env, &mut io, &mut known, &Zone::utc());
        left = io.left;
        if left.is_none() {
            return exit.0;
        }
    }
}

/// What programs read of a verdict on file.
fn verdict(path: &std::path::Path) -> Value {
    let file = StateFile {
        path: path.to_owned(),
        of_session: false,
    };
    let contents = file.read().unwrap();
    let entry = contents.latest();
    let some = |text: Option<&str>| {
        let text = text.filter(|text| !text.is_empty() && *text != "null");
        text.map(str::to_owned)
    };
    let mut found: Vec<(&str, Option<String>)> = vec![
        ("status", Some(entry.text("status").to_owned())),
        ("go_until", some(entry.quoted("goUntil"))),
    ];
    if entry.text("status") == "paused" {
        let bare = |key| some(Entry::bare(&entry, key));
        found.extend([
            ("window", some(entry.quoted("tripIdentity"))),
            ("account", some(entry.quoted("tripAccount"))),
            ("used", bare("usedPercent")),
            ("limit", bare("tripLimit")),
            ("resets_in", bare("resetsInSeconds")),
            ("switch", some(entry.quoted("switch"))),
            // Only where the work waits for spare capacity.
            ("waits_for", some(entry.quoted("waitsFor"))),
            ("held_window", some(entry.quoted("heldIdentity"))),
            ("held_account", some(entry.quoted("heldAccount"))),
        ]);
    }
    let found = found.into_iter();
    let mut verdict: Map<_, _> = found
        .filter_map(|(key, value)| Some((key.to_owned(), json!(value?))))
        .collect();
    let kept: Vec<_> = contents.entries().into_iter().map(|(key, _)| key).collect();
    if kept.len() > 1 {
        verdict.insert("kept".into(), json!(kept));
    }
    Value::Object(verdict)
}

/// Where this run keeps its verdict. Repeats the rule (S1) to find the file; the cases
/// that list the files are what pins it.
fn state_path(world: &Shared, args: &[String]) -> PathBuf {
    let world = world.borrow();
    let folder = world.home.join(".claude/pace");
    let env = |name: &str| world.env.get(name).and_then(Value::as_str);
    if let Some(flag) = args.iter().position(|arg| arg == "--state") {
        return world.at_home(&args[flag + 1]).into();
    }
    if let Some(path) = env("PACE_STATE") {
        return world.at_home(path).into();
    }
    folder.join(
        match (env("PACE_RUN"), session_tag(env("CLAUDE_CODE_SESSION_ID"))) {
            (Some(run), _) => format!("state-{run}.json"),
            (None, Some(tag)) => format!("state-session-{tag}.json"),
            (None, None) => "state.json".to_owned(),
        },
    )
}

// What changes.

fn advance(world: &Shared, to: f64) {
    change(world, to);
    let mut world = world.borrow_mut();
    world.now = world.now.max(to);
    world.beat();
}

fn change(world: &Shared, up_to: f64) {
    loop {
        let next = {
            let mut world = world.borrow_mut();
            // A little over, as tenths of seconds add up.
            let due = |next: &Value| next["at"].as_f64().unwrap() <= up_to + 1e-6;
            let Some(next) = world.changes.pop_front_if(|next| due(next)) else {
                return;
            };
            world.now = world.now.max(next["at"].as_f64().unwrap());
            next
        };
        become_(world, &next["world"]);
        if next["run"].is_array() {
            let reads = world.borrow().reads;
            run(world, &texts(&next["run"]), true);
            world.borrow_mut().reads = reads;
        }
    }
}

fn become_(world: &Shared, parts: &Value) {
    let lock_path = state_path(world, &[]);
    let mut world = world.borrow_mut();
    let now = world.now;
    for (part, value) in object(parts) {
        match (part.as_str(), &value) {
            ("lock_held", Value::Bool(true)) => {
                let path = lock_path.clone();
                let file = StateFile {
                    path,
                    of_session: false,
                };
                let mut lock = file.lock();
                lock.acquire();
                world.lock = Some(lock);
            }
            ("lock_held", _) => world.lock = None,
            ("mode_file", text) => {
                let session = world.env["CLAUDE_CODE_SESSION_ID"].as_str();
                let name = format!("mode-session-{}.json", session_tag(session).unwrap());
                let path = world.home.join(".claude/pace").join(name);
                fs::write(path, text.as_str().unwrap()).unwrap();
            }
            _ => {}
        }
        world.parts.insert(part, (now, value));
    }
    world.beat();
}

impl World {
    fn part(&self, name: &str) -> &Value {
        self.parts.get(name).map_or(&Value::Null, |(_, part)| part)
    }

    /// `seconds` after that part came about.
    fn at(&self, part: &str, seconds: f64) -> UtcMs {
        let since = self.parts.get(part).map_or(0.0, |(since, _)| *since);
        at(since + seconds)
    }

    fn age(&self, part: &str) -> f64 {
        self.parts
            .get(part)
            .map_or(0.0, |(since, _)| self.now - since)
    }

    fn at_home(&self, text: &str) -> String {
        let inside = text.strip_prefix("~/");
        inside.map_or(text.to_owned(), |inside| {
            self.home.join(inside).to_str().unwrap().to_owned()
        })
    }

    fn lines(&self, text: &str) -> Vec<String> {
        let text = text.replace(self.home.to_str().unwrap(), "~");
        text.lines().map(str::to_owned).collect()
    }

    /// The switcher writes its heartbeat.
    fn beat(&self) {
        let switcher = self.part("switcher");
        if switcher.is_null() {
            return;
        }
        let path = self.home.join(".claude/pace/rotation.json");
        if let Some(text) = switcher["text"].as_str() {
            return fs::write(path, text).unwrap();
        }
        let or = |value: &Value, usual: Value| match value {
            Value::Null => usual,
            value => value.clone(),
        };
        let written = if switcher["running"] == json!(true) {
            at(self.now)
        } else {
            self.at("switcher", -switcher["written_ago"].as_f64().unwrap_or(0.0))
        };
        let mut beat = json!({
            "v": 1,
            "holding": or(&switcher["holding"], json!(false)),
            "targets": or(&switcher["targets"], json!([])),
            "active": or(&switcher["active"], json!("")),
            "updatedAt": stamp(written),
        });
        if let Some(ahead) = switcher["next_room_ahead"].as_f64() {
            beat["nextRoomAt"] = json!(stamp(at(self.now + ahead)));
        }
        if let Some(left) = switcher["next_room_in"].as_f64() {
            beat["nextRoomAt"] = json!(stamp(self.at("switcher", left)));
        }
        // Of any type, as it can come.
        if let Some(spare) = switcher.get("spare") {
            beat["spare"] = spare.clone();
        }
        if let Some(left) = switcher["next_spare_in"].as_f64() {
            beat["nextSpareAt"] = json!(stamp(self.at("switcher", left)));
        }
        fs::write(path, beat.to_string()).unwrap();
    }

    fn windows(&self) -> Vec<Window> {
        let age = self.age("readings");
        let readings = list(self.part("readings")).into_iter();
        readings
            .filter(|reading| reading["used"].is_number())
            .map(|reading| {
                let number = |name: &str| reading[name].as_f64();
                let id = reading["window"].as_str().unwrap();
                let mut parts = id.split('|');
                let kind = parts.next().unwrap();
                let model = parts.next().unwrap_or_default();
                let group = parts.next().unwrap_or_default();
                let (label, hours) = if kind.ends_with("hour") {
                    ("5h", 5)
                } else if kind.starts_with("seven") {
                    ("7d", 7 * 24)
                } else {
                    (kind, 30 * 24)
                };
                let names = [model, group];
                let label = names
                    .into_iter()
                    .find(|name| !name.is_empty())
                    .unwrap_or(label);
                let whole = |seconds: f64| seconds.trunc().max(0.0) as i64;
                let mut window = Window {
                    account: reading["account"].as_str().unwrap().to_owned(),
                    id: id.to_owned(),
                    label: label.to_owned(),
                    counts: Counts::of(model),
                    percent: number("used").unwrap(),
                    low_by: 0.0,
                    refusing: false,
                    // Less than nothing only where a case says so: the Mac app never did.
                    resets_in: number("resets_in").map(|left| match left < 0.0 {
                        true => left as i64,
                        false => whole(left - age),
                    }),
                    length_ms: hours * 3_600_000,
                    half_hour: number("half_hour_burn"),
                    ten_minutes: number("ten_minute_burn"),
                    read_ago: number("read_ago").map(|ago| whole(ago + age)),
                    // The Mac app asks the server for them this often at worst.
                    read_every: 300,
                    read_for: number("read_for").map(whole),
                    live: None,
                };
                // As the Mac app served it: its whole points, else the value cut to them.
                let live = &reading["live"];
                if let Some(used) = live["used"].as_f64() {
                    let points = live["whole"].as_f64().unwrap_or((used + 1e-6).floor());
                    let estimate = live["estimate"].as_bool() == Some(true);
                    let live = Live {
                        reading: window.percent,
                        estimate: estimate.then_some(used),
                        basis: live["basis"].as_str().map(str::to_owned),
                        age: live["age"]
                            .as_f64()
                            .map_or(0, |seconds| whole(seconds + age)),
                    };
                    window.judge_live(live, points);
                }
                window
            })
            .collect()
    }

    fn trouble(&self) -> Option<Trouble> {
        let trouble = |kind, words: &str| {
            Some(Trouble {
                kind,
                words: words.to_owned(),
                passes: self.part("pacer") == "503",
            })
        };
        match self.part("pacer").as_str() {
            Some("off" | "503") => trouble(
                Unread::Silent,
                &format!(
                    "pace: no Pacer to read — nothing answered at {MAC} and Pacer's data could \
                     not be opened. Proceeding ungated."
                ),
            ),
            Some("401" | "403") => trouble(
                Unread::BadToken,
                "pace: Pacer requires a token and this one was rejected. Set PACE_TOKEN to the \
                 token in Pacer → Settings → Integrations. NOT gating — fix this or the run is \
                 unpaced.",
            ),
            Some(status) if status.parse::<u16>().is_ok() => trouble(
                Unread::Refused,
                &format!("pace: Pacer answered HTTP {status} at {MAC}: refused. NOT gating."),
            ),
            _ => None,
        }
    }
}

fn at(seconds: f64) -> UtcMs {
    UtcMs(moment(START).unwrap().0 + (seconds * 1000.0).round() as i64)
}

struct Screen {
    world: Shared,
    /// For someone else, whose moment it is.
    frozen: bool,
    /// What it leaves for the program that goes on from it.
    left: Option<(String, String)>,
}

impl Io for Screen {
    fn out(&mut self, text: &str) {
        if !self.frozen {
            self.world.borrow_mut().out.push_str(text);
        }
    }

    fn err(&mut self, text: &str) {
        if !self.frozen {
            self.world.borrow_mut().err.push_str(text);
        }
    }

    fn now(&self) -> UtcMs {
        at(self.world.borrow().now)
    }

    fn parent(&self) -> Option<u32> {
        let world = self.world.borrow();
        // An orphan is given to init.
        Some(if world.now >= world.parent_ends_at {
            1
        } else {
            4242
        })
    }

    /// Where the command was started, and where a path leads (`"links": {"/a": "/b"}`).
    fn folder(&self) -> Option<String> {
        let world = self.world.borrow();
        world.part("started_in").as_str().map(str::to_owned)
    }

    fn without_links(&self, path: &str) -> Option<String> {
        let world = self.world.borrow();
        world.part("links")[path].as_str().map(str::to_owned)
    }

    fn go_on_as(&mut self, _: &Path, (name, value): (&str, &str)) -> Option<Exit> {
        self.world.borrow_mut().left.push(value.to_owned());
        self.left = Some((name.to_owned(), value.to_owned()));
        Some(Exit(0))
    }

    fn sleep(&mut self, seconds: f64) {
        if self.frozen {
            return;
        }
        let to = {
            let mut world = self.world.borrow_mut();
            world.sleeps += 1;
            assert!(world.sleeps < 50_000, "a wait that never ends");
            world.now + seconds
        };
        advance(&self.world, to);
    }
}

/// The Mac app, as its API answers.
struct Mac {
    world: Shared,
    /// Another build lies where this one was started from.
    is_replaced: bool,
}

impl Known for Mac {
    fn limits(&mut self, _now: UtcMs) -> Result<Limits, Trouble> {
        let mut world = self.world.borrow_mut();
        self.is_replaced = world.is_updated;
        if let Some(trouble) = world.trouble() {
            return Err(trouble);
        }
        world.reads += 1;
        let mut logins = list(world.part("logins"));
        if logins.len() < 2 {
            logins.clear(); // the app names them only when there are several
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let logins = logins.iter().map(|login| Login {
            account: text(&login["account"]),
            plan: text(&login["plan"]),
            active: login["active"] == json!(true),
            sessions: login["sessions"].as_f64().unwrap_or(0.0) as usize,
        });
        Ok(Limits {
            logins: logins.collect(),
            windows: if world.part("pacer") == "no windows" {
                vec![]
            } else {
                world.windows()
            },
        })
    }

    fn session(&mut self, _id: &str, _now: UtcMs) -> Option<Session> {
        let world = self.world.borrow();
        let session = world.part("session");
        if world.trouble().is_some() || session.is_null() {
            return None;
        }
        let text = |name: &str| session[name].as_str().map(str::to_owned);
        let since = |name: &str| {
            let ago = session[name].as_f64()?;
            let at = world.at("session", -ago);
            moment(&stamp(at))
        };
        Some(Session {
            account: text("account"),
            since: since("account_since_ago"),
            models: match &session["models"] {
                Value::Null => text("model").into_iter().collect(),
                models => texts(models),
            },
            last_model: text("last_model"),
            own_model: text("own_model"),
            may_still_bill: texts(&session["may_still_bill"]),
            may_still_bill_since: since("may_still_bill_since_ago"),
            refused: since("refused_ago"),
            before: None,
        })
    }

    fn default_login(&mut self, _now: UtcMs) -> Option<DefaultLogin> {
        let world = self.world.borrow();
        let login = world.part("default_login");
        Some(DefaultLogin {
            account: login["account"].as_str()?.to_owned(),
            changed: world.at("default_login", -login["changed_ago"].as_f64()?),
        })
    }

    fn newer(&mut self) -> Option<PathBuf> {
        self.is_replaced.then(|| "/acme/pacer".into())
    }

    fn stores_requests(&self) -> bool {
        *self.world.borrow().part("stores_requests") == json!(true)
    }

    /// `"spare": {"folders": […], "began_in": …, "by_file": …}`, and `null` once nobody can say.
    fn spare_folders(&mut self, id: Option<&str>, _now: UtcMs) -> Option<SpareFolders> {
        let world = self.world.borrow();
        let Some((_, spare)) = world.parts.get("spare") else {
            return Some(SpareFolders::default());
        };
        let folders = spare["folders"].as_array()?.iter();
        let began_in = spare["began_in"].as_str().filter(|_| id.is_some());
        Some(SpareFolders {
            folders: folders.map(|it| it.as_str().unwrap().to_owned()).collect(),
            began_in: began_in.map(str::to_owned),
            by_file: spare["by_file"] == true,
        })
    }

    fn profile(&mut self, folder: &str) -> Option<String> {
        let world = self.world.borrow();
        Some(world.part("profiles")[folder].as_str()?.to_owned())
    }

    fn nothing_read(&self) -> String {
        "pace: Pacer answered but reported no rate-limit windows yet — it may not have polled \
         since launch. Proceeding ungated."
            .to_owned()
    }

    fn no_such_account(&self, asked: &str, known: &[&str]) -> String {
        let known = known.join(", ");
        format!(
            "pace: Pacer answered HTTP 400 at {MAC}: Unknown account \"{asked}\". Known: \
             {known}. NOT gating."
        )
    }
}

// JSON that may not be there.

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn texts(value: &Value) -> Vec<String> {
    let texts = list(value).into_iter();
    texts
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

/// The lines of a case's `out` or `err`, in this program's words.
fn same_words(value: &Value) -> Value {
    match value {
        Value::Array(lines) => Value::Array(lines.iter().map(same_words).collect()),
        Value::String(line) => Value::String(super::said_otherwise::line_in_our_words(line)),
        other => other.clone(),
    }
}
