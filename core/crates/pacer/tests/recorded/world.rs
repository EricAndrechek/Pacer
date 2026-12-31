//! One recorded case in a home folder of its own: the facts a store would hold, the
//! program started with them, and what came of it.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use pacer_domain::{
    AccountId, AccountLink, Amount, Evidence, Extras, Fact, LimitReading, LimitScope, ModelId,
    Request, RequestId, SessionId, SourceId, TRANSCRIPT, Tokens, UtcMs, WindowId, WindowKind,
    WriterId,
};
use pacer_engine::{Rules, price_list};
use pacer_ports::{Batch, Rederive, Store, StoreError, WriterRole};
use pacer_store_sqlite::SqliteStore;
use serde_json::{Map, Value, json};

use super::common::{Daemon, Home, small_program};
use super::compare::differences;
use super::{list, object, texts};

/// Said of a step that names a folder of Claude's, as the daemon is started with none.
pub const ANOTHER_FOLDER: &str = ", for another folder of Claude's";
/// Said of a step that names a file for its verdict as no session names one.
pub const ANOTHER_NAME: &str = ", for a file that is named otherwise";

/// What is different from the record, all that came of each step, how often a daemon was
/// asked for a look, and what the small program said of each step: the command, and whether
/// the daemon ran it, or why not.
pub type Told = (
    Vec<String>,
    Vec<Map<String, Value>>,
    u64,
    Vec<(String, String)>,
);

/// 2026-01-14T09:00:00Z, when every case starts.
const START: i64 = 1_768_381_200_000;

pub struct World {
    /// Answers each look of the commands, where the case is run beside one. Before the home,
    /// which it is ended before.
    daemon: Option<Daemon>,
    /// The small program that agents start for a gate and a status, where each step is run
    /// through it (`pacer-gate`).
    small: Option<PathBuf>,
    /// What it said of each step: the command, and whether the daemon ran it, or why not.
    told: Vec<(String, String)>,
    home: Home,
    store: SqliteStore,
    rules: Rules,
    /// In seconds from the start.
    now: f64,
    changes: VecDeque<Value>,
    switcher: Option<(f64, Value)>,
    /// The models the session asks, and how many requests it made.
    models: Vec<String>,
    requests: u32,
}

fn at(seconds: f64) -> UtcMs {
    UtcMs(START + (seconds * 1000.0).round() as i64)
}

impl World {
    pub fn new(case: &Value) -> Self {
        Self::with(case, false)
    }

    /// The same beside a daemon that goes by the same clock, and answers what the commands
    /// would read from the store.
    pub fn beside_a_daemon(case: &Value) -> Self {
        Self::with(case, true)
    }

    /// The same, with each step run through the small program that agents start for a gate and
    /// a status, which hands those on to the daemon: they come out as the program has them.
    pub fn through_the_small_program(case: &Value) -> Self {
        let mut world = Self::with(case, true);
        world.small = Some(small_program());
        world
    }

    /// How often the daemon was asked for a look.
    pub fn looks(&self) -> u64 {
        let daemon = self.daemon.as_ref().unwrap();
        daemon.json("/")["requests"]["socket"]["/v1/look"]
            .as_u64()
            .unwrap_or(0)
    }

    fn with(case: &Value, beside_a_daemon: bool) -> Self {
        let home = Home::new();
        fs::create_dir_all(home.path(".claude/pace")).unwrap();
        // A store that was used before. What is written into a new one, about the machine,
        // would be news to the first wait, which then looks again sooner.
        home.run("json");
        let daemon = beside_a_daemon.then(|| {
            let clock = home.path("clock");
            fs::write(&clock, START.to_string()).unwrap();
            let mut command = home.command("daemon");
            command.env("PACER_TEST_DAEMON_CLOCK", &clock);
            Daemon::started(command, &home)
        });
        let mut world = Self {
            daemon,
            small: None,
            told: vec![],
            store: SqliteStore::open(&home.data()).unwrap(),
            home,
            rules: Rules::new(&price_list(None).0),
            now: 0.0,
            changes: list(&case["changes"]).into(),
            switcher: None,
            models: vec![],
            requests: 0,
        };
        if case["state_file"].is_array() {
            let text = texts(&case["state_file"]).join("\n") + "\n";
            fs::write(world.state_path(&case["env"], &[]), text).unwrap();
        }
        world.become_(&case["world"], &case["env"]);
        world.advance(0.0, &case["env"]);
        world
    }

    /// What is different from the record, and all that came of each step, and how often a
    /// daemon was asked for a look.
    pub fn run_and_tell(self, case: &Value) -> (Vec<String>, Vec<Map<String, Value>>, u64) {
        let (wrong, all, looks, _) = self.run_and_tell_all(case);
        (wrong, all, looks)
    }

    /// The same, and what the small program said of each step, where they ran through it.
    pub fn run_and_tell_all(mut self, case: &Value) -> Told {
        let mut wrong = vec![];
        let mut all = vec![];
        let steps = list(&case["steps"]);
        for (nth, step) in steps.iter().enumerate() {
            let mut env = object(&case["env"]);
            env.extend(object(&step["env"]));
            let env = Value::Object(env);
            if let Some(at) = step["at"].as_f64() {
                self.advance(at, &env);
            }
            let came = self.take(step, &env, nth + 1 == steps.len());
            let name = case["name"].as_str().unwrap();
            let found = differences(step, &object(&step["expect"]), &came).into_iter();
            wrong
                .extend(found.map(|found| format!("{name}, step {nth} {}, {found}", step["args"])));
            all.push(came);
        }
        let looks = self.daemon.as_ref().map_or(0, |_| self.looks());
        (wrong, all, looks, std::mem::take(&mut self.told))
    }

    fn take(&mut self, step: &Value, env: &Value, is_last: bool) -> Map<String, Value> {
        let args: Vec<_> = texts(&step["args"]);
        self.work(env);
        let began = self.now;
        let clock = self.home.path("clock");
        let asked = clock.with_extension("asked");
        let program = self.small.clone();
        let program = program.unwrap_or_else(|| env!("CARGO_BIN_EXE_pacer").into());
        let told = self.home.path("told");
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("HOME", self.home.path(""))
            .env("PACER_DATA_DIR", self.home.data())
            .env("PACER_TEST_CLOCK", &clock)
            .env("TZ", "UTC")
            .env("ALL_PROXY", "http://127.0.0.1:1") // where nobody is
            .args(args.iter().map(|arg| self.at_home(arg)))
            .stdin(Stdio::null())
            .stdout(fs::File::create(self.home.path("out")).unwrap())
            .stderr(fs::File::create(self.home.path("err")).unwrap());
        for (name, value) in object(env) {
            command.env(name, self.at_home(value.as_str().unwrap()));
        }
        if self.small.is_some() {
            // As long as a busy machine may need: the small program's own patience is a
            // test of its own (`handed.rs`).
            command
                .env("PACER_TEST_GATE_TOLD", &told)
                .env("PACER_TEST_GATE_HEAD_MS", "10000");
        }
        self.tick();
        let mut child = command.spawn().unwrap();
        while child.try_wait().unwrap().is_none() {
            let Ok(until) = fs::read_to_string(&asked) else {
                std::thread::sleep(Duration::from_micros(200));
                continue;
            };
            fs::remove_file(&asked).unwrap();
            let until: i64 = until.parse().unwrap();
            self.advance((until - START) as f64 / 1000.0, env);
        }
        let status = child.wait().unwrap();
        if self.small.is_some() {
            let said = fs::read_to_string(&told).unwrap_or_default();
            let _ = fs::remove_file(&told);
            let said = said.lines().next().unwrap_or("nothing").split('\t').next();
            let mut word = args.first().cloned().unwrap_or_default();
            // The daemon runs nothing for another folder of Claude's than its own.
            if object(env).contains_key("CLAUDE_CONFIG_DIR") {
                word.push_str(ANOTHER_FOLDER);
            }
            // Nor for a verdict file that could be any other of the pace folder's.
            let state = self.state_path(env, &args);
            let named = state.file_name().unwrap_or_default().to_string_lossy();
            if named != "state.json" && !named.starts_with("state-") {
                word.push_str(ANOTHER_NAME);
            }
            self.told.push((word, said.unwrap_or_default().to_owned()));
        }
        let mut came = Map::new();
        came.insert("exit".into(), json!(status.code()));
        for what in ["out", "err"] {
            let lines = self.lines(&self.home.path(what));
            if what == "out" || !lines.is_empty() {
                came.insert(what.into(), json!(lines));
            }
        }
        let took = ((self.now - began) * 10.0).round() / 10.0;
        if took > 0.0 {
            let whole = took.fract() == 0.0;
            let took = if whole {
                json!(took as i64)
            } else {
                json!(took)
            };
            came.insert("took".into(), took);
        }
        let path = self.state_path(env, &args);
        if path.exists() {
            came.insert("verdict".into(), verdict(&path));
            if is_last {
                let mut lines = self.lines(&path);
                if self.daemon.is_some() {
                    lines = without_room_file(lines);
                }
                came.insert("state_file".into(), json!(lines));
            }
        }
        let folder = fs::read_dir(self.home.path(".claude/pace")).unwrap();
        let mut files: Vec<_> = folder
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        came.insert("files".into(), json!(files));
        came
    }

    fn at_home(&self, text: &str) -> String {
        let inside = text.strip_prefix("~/");
        inside.map_or(text.to_owned(), |inside| {
            self.home.path(inside).to_str().unwrap().to_owned()
        })
    }

    fn lines(&self, file: &Path) -> Vec<String> {
        let text = fs::read_to_string(file).unwrap();
        let home = self.home.path("");
        let home = home.to_str().unwrap().trim_end_matches('/');
        text.replace(home, "~").lines().map(str::to_owned).collect()
    }

    fn state_path(&self, env: &Value, args: &[String]) -> PathBuf {
        let get = |name: &str| env[name].as_str().filter(|value| !value.is_empty());
        if let Some(flag) = args.iter().position(|arg| arg == "--state") {
            return self.at_home(&args[flag + 1]).into();
        }
        if let Some(path) = get("PACE_STATE") {
            return self.at_home(path).into();
        }
        let tag = match (get("PACE_RUN"), get("CLAUDE_CODE_SESSION_ID")) {
            (Some(run), _) => format!("-{run}"),
            (None, Some(session)) => format!("-session-{}", tag(session)),
            (None, None) => String::new(),
        };
        self.home.path(&format!(".claude/pace/state{tag}.json"))
    }

    // What changes.

    fn tick(&self) {
        let clock = self.home.path("clock");
        let written = clock.with_extension("written");
        fs::write(&written, at(self.now).0.to_string()).unwrap();
        fs::rename(written, clock).unwrap();
    }

    fn advance(&mut self, to: f64, env: &Value) {
        while self
            .changes
            .front()
            .is_some_and(|next| next["at"].as_f64().unwrap() <= to + 1e-6)
        {
            let next = self.changes.pop_front().unwrap();
            self.now = self.now.max(next["at"].as_f64().unwrap());
            self.become_(&next["world"], env);
            if next["run"].is_array() {
                let step = json!({"args": next["run"]});
                let changes = std::mem::take(&mut self.changes);
                self.take(&step, env, false);
                self.changes = changes;
            }
        }
        self.now = self.now.max(to);
        self.beat();
        self.tick();
    }

    fn become_(&mut self, parts: &Value, env: &Value) {
        let mut facts = vec![];
        for reading in list(&parts["readings"]) {
            facts.extend(self.readings(&reading).into_iter().map(Fact::from));
        }
        let has_default =
            !parts["default_login"].is_null() || parts["session"]["account_since_ago"].is_number();
        for login in list(&parts["logins"]) {
            if login["active"] == json!(true) && !has_default {
                let ago = if self.now > 0.0 { 0.0 } else { 90_000.0 };
                facts.push(self.link(login["account"].as_str().unwrap(), ago, None));
            }
        }
        if let Some(session) = parts["session"].as_object() {
            facts.extend(self.session(session, env));
        }
        if let Some(login) = parts["default_login"].as_object() {
            let ago = login["changed_ago"].as_f64().unwrap();
            facts.push(self.link(login["account"].as_str().unwrap(), ago, None));
        }
        self.store(facts);
        if let Some(text) = parts["mode_file"].as_str() {
            let session = env["CLAUDE_CODE_SESSION_ID"].as_str().unwrap();
            let name = format!(".claude/pace/mode-session-{}.json", tag(session));
            fs::write(self.home.path(&name), text).unwrap();
        }
        if !parts["switcher"].is_null() {
            self.switcher = Some((self.now, parts["switcher"].clone()));
        }
        self.beat();
    }

    fn link(&self, account: &str, ago: f64, session: Option<&str>) -> Fact {
        AccountLink {
            provider: pacer_source_claude::provider(),
            writer: self.store.id().clone(),
            at: at(self.now - ago),
            account: Some(AccountId::in_realm("anthropic", account)),
            session: session.map(SessionId::new),
            login: None,
            evidence: Evidence::LoginFile,
            plan: None,
            name: None,
            extras: Extras::default(),
        }
        .into()
    }

    fn session(&mut self, session: &Map<String, Value>, env: &Value) -> Vec<Fact> {
        let id = env["CLAUDE_CODE_SESSION_ID"].as_str().unwrap_or("s1");
        let get = |name: &str| session.get(name).and_then(Value::as_f64);
        let mut facts = vec![];
        let doubt = texts(session.get("may_still_bill").unwrap_or(&Value::Null));
        let account = session.get("account").and_then(Value::as_str);
        let since = get("account_since_ago");
        let since = since.or(get("may_still_bill_since_ago"));
        if let (Some(account), Some(ago)) = (account, since) {
            facts.push(self.link(account, ago, None));
        }
        match &doubt[..] {
            [] => facts.extend(account.map(|account| self.link(account, 1.0, Some(id)))),
            others => {
                for (nth, other) in others.iter().enumerate() {
                    let ago = since.unwrap() + 3600.0 + nth as f64;
                    facts.push(self.link(other, ago, None));
                    facts.push(self.link(other, ago - 60.0, Some(id)));
                }
            }
        }
        self.models = match session.get("models") {
            Some(models) => texts(models),
            None => {
                let model = session.get("model").and_then(Value::as_str);
                model.map(str::to_owned).into_iter().collect()
            }
        };
        facts
    }

    /// The session is at it when it asks, and its requests are in the store.
    fn work(&mut self, env: &Value) {
        let Some(session) = env["CLAUDE_CODE_SESSION_ID"].as_str() else {
            return;
        };
        let mut facts = vec![];
        // The Mac app cannot tell which of several its own thread runs. Here only a transcript
        // does, and not a store that was filled from another one.
        let source = match self.models.len() {
            0 | 1 => TRANSCRIPT,
            _ => "old-store",
        };
        for model in self.models.clone() {
            self.requests += 1;
            let request = Request {
                provider: pacer_source_claude::provider(),
                writer: self.store.id().clone(),
                other_writers: vec![],
                source: SourceId::new(source),
                reader: 1,
                at: at(self.now),
                id: RequestId::new(format!("r{}", self.requests), None),
                session: Some(SessionId::new(session)),
                other_sessions: vec![],
                turn: None,
                model: Some(ModelId::new(model)),
                folder: Some("/w/acme".to_owned()), // as each line of a transcript has one
                other_folders: vec![],
                login: None,
                client: None,
                finished: true,
                tokens: Tokens::default(),
                speed: None,
                region: None,
                cost: None,
                extras: Extras::default(),
            };
            facts.push(request.into());
        }
        self.store(facts);
    }

    fn store(&self, facts: Vec<Fact>) {
        if facts.is_empty() {
            return;
        }
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = loop {
            match self.store.writer(WriterRole::Command) {
                // A daemon is writing, for a moment.
                Err(StoreError::Busy(_)) => std::thread::sleep(Duration::from_millis(2)),
                ledger => break ledger.unwrap(),
            }
        };
        while ledger.rederive(&self.rules, 1000).unwrap() != Rederive::Done {}
        ledger.apply(batch, &self.rules).unwrap();
    }

    /// One reading, and those before it that its burns come from.
    fn readings(&self, reading: &Value) -> Vec<LimitReading> {
        let get = |name: &str| reading[name].as_f64();
        let Some(used) = get("used") else {
            return vec![];
        };
        let id = reading["window"].as_str().unwrap();
        let [kind, model, group] = {
            let mut parts = id.split('|');
            [(); 3].map(|()| parts.next().unwrap_or_default())
        };
        let hours = if kind.ends_with("hour") {
            5
        } else if kind.starts_with("seven") {
            7 * 24
        } else {
            30 * 24
        };
        let (scope, of, label) = match (model, group) {
            ("", "") if hours == 5 => (LimitScope::Account, None, "5h"),
            ("", "") if hours == 7 * 24 => (LimitScope::Account, None, "7d"),
            ("", "") => (LimitScope::Account, None, kind),
            ("", group) => (LimitScope::Group, Some(group), group),
            (model, _) => (LimitScope::Model, Some(model), model),
        };
        let newest = self.now - get("read_ago").unwrap_or(0.0);
        let one = |before: f64, used: f64| LimitReading {
            provider: pacer_source_claude::provider(),
            writer: WriterId::new(self.store.id().as_str()),
            other_writers: vec![],
            at: at(newest - before),
            undated: false,
            source: SourceId::new("plugin"),
            account: Some(AccountId::in_realm(
                "anthropic",
                reading["account"].as_str().unwrap(),
            )),
            linked: false,
            session: None,
            unheard: false,
            login: None,
            window: WindowId::new(kind),
            label: Some(label.to_owned()),
            kind: WindowKind::Fixed,
            length_ms: Some(hours * 3_600_000),
            scope: scope.clone(),
            scope_of: of.map(str::to_owned),
            scope_is_number: false,
            amount: Amount::share(used / 100.0),
            step: None,
            low_by: None,
            starts: None,
            resets: get("resets_in").map(|left| at(self.now + left)),
            at_end: vec![],
            refusing: None,
            binding: None,
            severity: None,
            extras: Extras::default(),
        };
        let mut all = vec![one(0.0, used)];
        if let Some(burn) = get("ten_minute_burn") {
            all.push(one(600.0, used - burn / 6.0));
        }
        if let Some(ago) = get("read_for").filter(|ago| *ago > 0.0) {
            all.push(one(ago, used));
        }
        if let Some(burn) = get("half_hour_burn") {
            let before = 1_500.0;
            all.push(one(before, used - burn * before / 3600.0));
        }
        all.retain(|reading| reading.amount.fraction >= Some(0.0));
        all
    }

    /// The switcher writes its heartbeat.
    fn beat(&self) {
        let Some((since, switcher)) = &self.switcher else {
            return;
        };
        let path = self.home.path(".claude/pace/rotation.json");
        if let Some(text) = switcher["text"].as_str() {
            return fs::write(path, text).unwrap();
        }
        let written = if switcher["running"] == json!(true) {
            self.now
        } else {
            since - switcher["written_ago"].as_f64().unwrap_or(0.0)
        };
        let or = |value: &Value, usual: Value| match value {
            Value::Null => usual,
            value => value.clone(),
        };
        let mut beat = json!({
            "v": 1,
            "holding": or(&switcher["holding"], json!(false)),
            "targets": or(&switcher["targets"], json!([])),
            "active": or(&switcher["active"], json!("")),
            "updatedAt": stamp(written),
        });
        if let Some(ahead) = switcher["next_room_ahead"].as_f64() {
            beat["nextRoomAt"] = json!(stamp(self.now + ahead));
        }
        if let Some(left) = switcher["next_room_in"].as_f64() {
            beat["nextRoomAt"] = json!(stamp(since + left));
        }
        let new = path.with_extension("new");
        fs::write(&new, beat.to_string()).unwrap();
        fs::rename(new, path).unwrap();
    }
}

/// The program names files after the first eight letters of a session's id.
fn tag(session: &str) -> String {
    session.chars().take(8).collect()
}

fn stamp(seconds: f64) -> String {
    let UtcMs(ms) = at(seconds);
    let day = pacer_domain::Zone::utc().day_of(UtcMs(ms));
    let s = ms.div_euclid(1000).rem_euclid(86_400);
    format!("{day}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// What programs read of a verdict on file.
/// A state file but for where its pauses can be waited out: a verdict names the file that
/// paused sessions wait on only where a daemon keeps that (`core/docs/gate.md`, "A wait with
/// no process"), and that is all that a pause beside one says on purpose that one read from
/// the store alone does not. `a_pause_says_where_it_can_be_waited_out_where_a_daemon_keeps_that`
/// is about that.
fn without_room_file(lines: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = vec![];
    for line in lines {
        let member = line.trim_start().strip_prefix("\"roomFile\": ");
        let is_room =
            member.is_some_and(|path| path.trim_end_matches(',').ends_with("room.json\""));
        if !is_room {
            kept.push(line);
            continue;
        }
        // The last of its object: the one before it was followed by it.
        if !line.ends_with(',')
            && let Some(before) = kept.last_mut()
            && before.ends_with(',')
        {
            before.pop();
        }
    }
    kept
}

fn verdict(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap();
    let file = serde_json::from_str(&text).unwrap_or_else(|_| {
        // Cut short: scripts still look for this.
        let status = ["go", "paused"].into_iter();
        let mut status =
            status.filter(|status| text.contains(&format!("\"status\": \"{status}\"")));
        json!({"status": status.next()})
    });
    let mut found = Map::new();
    let mut add = |name: &str, value: &Value| {
        if !value.is_null() && *value != json!("") {
            found.insert(
                name.to_owned(),
                json!(value.as_str().map_or(value.to_string(), Into::into)),
            );
        }
    };
    add("status", &file["status"]);
    add("go_until", &file["goUntil"]);
    if file["status"] == "paused" {
        for (name, key) in [
            ("window", "tripIdentity"),
            ("account", "tripAccount"),
            ("used", "usedPercent"),
            ("limit", "tripLimit"),
            ("resets_in", "resetsInSeconds"),
            ("switch", "switch"),
        ] {
            add(name, &file[key]);
        }
    }
    let kept: Vec<_> = object(&file["verdicts"])
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    if kept.len() > 1 {
        found.insert("kept".into(), json!(kept));
    }
    Value::Object(found)
}
