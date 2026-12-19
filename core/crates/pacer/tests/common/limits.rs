//! A home whose limits are told by the inbox, and a clock of its own.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::process::{Child, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};

use super::Home;

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
/// 2026-01-14T09:00:00Z.
pub const NINE: i64 = 1_768_381_200_000;

/// A home with a clock of its own.
pub struct World {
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
        let mut world = Self {
            home,
            now,
            env: BTreeMap::new(),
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
        let file = format!("inbox/plugin-{}-{session}.json", self.told);
        let mut file = fs::File::create(self.home.data().join(file)).unwrap();
        file.write_all(message.to_string().as_bytes()).unwrap();
        // It comes when it says, and not later than the clock of this computer has it.
        let at = Duration::from_millis(self.now.unsigned_abs());
        file.set_modified(UNIX_EPOCH + at).unwrap();
    }

    pub fn start(&self, line: &str, session: &str) -> Child {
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

    pub fn verdict(&self, name: &str) -> Value {
        let file = self.home.path(&format!(".claude/pace/{name}.json"));
        serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
    }
}

/// Its exit code, and everything it printed.
pub fn said(child: Child) -> (Option<i32>, String) {
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.code(), String::from_utf8(text).unwrap())
}
