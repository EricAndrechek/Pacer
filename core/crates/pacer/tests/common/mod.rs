//! A home folder with invented work in it, and the real program run in it.

// These tests start the program and wait, each file of them uses a part of this, and
// a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, dead_code, clippy::unwrap_used)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;

pub const OPUS: &str = "claude-opus-4-5-20251101";

/// Removed when the test is done.
pub struct Home(PathBuf);

impl Home {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self, inside: &str) -> PathBuf {
        self.0.join(inside)
    }

    /// Where the store of this home is.
    pub fn data(&self) -> PathBuf {
        self.path("data")
    }

    /// Adds lines to a transcript, below `.claude/projects` if not said otherwise.
    pub fn transcript(&self, file: &str, lines: &[String]) {
        self.add(&format!(".claude/projects/{file}"), lines);
    }

    pub fn add(&self, file: &str, lines: &[String]) {
        let path = self.path(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::options();
        let mut file = file.append(true).create(true).open(path).unwrap();
        file.write_all((lines.join("\n") + "\n").as_bytes())
            .unwrap();
    }

    /// `pacer` with these words, in this home and nothing else of the caller's.
    pub fn command(&self, line: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pacer"));
        command
            .args(line.split_whitespace())
            .env_clear()
            .env("HOME", &self.0)
            .env("PACER_DATA_DIR", self.data())
            .env("TZ", "UTC")
            .stdin(Stdio::null());
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path); // for git
        }
        command
    }

    pub fn run(&self, line: &str) -> Output {
        self.command(line).output().unwrap()
    }

    /// What it printed. It must have answered, and complained about nothing.
    pub fn text(&self, line: &str) -> String {
        answer(&self.run(line))
    }

    pub fn json(&self, line: &str) -> Value {
        serde_json::from_str(&self.text(&format!("{line} --json"))).unwrap()
    }

    /// How many requests are known in all.
    pub fn requests(&self) -> u64 {
        self.json("usage all")["total"]["requests"]
            .as_u64()
            .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        #[cfg(unix)]
        writable(&self.data(), true);
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn answer(output: &Output) -> String {
    let (out, err) = (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{}\n{out}\n{err}", output.status);
    assert_eq!(err, "");
    out
}

/// A folder and all that is in it.
#[cfg(unix)]
pub fn writable(folder: &Path, yes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let set = |path: &Path, mode: u32| {
        let mode = if yes { mode } else { mode & 0o555 };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    };
    set(folder, 0o700); // to see into it
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        match file.file_type() {
            Ok(kind) if kind.is_dir() => writable(&file.path(), yes),
            _ => set(&file.path(), 0o600),
        }
    }
    set(folder, 0o700);
}

/// One finished answer in the folder `cwd`, with 10 tokens read, 20 written, 1000
/// read from the cache, and 100 written to it for five minutes and 200 for an hour.
/// For [`OPUS`] that is 10×$5 + 20×$25 + 1000×$0.5 + 100×$6.25 + 200×$10 for a
/// million: $0.003675.
pub fn line(time: &str, id: &str, model: &str, cwd: &str) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{time}Z","requestId":"req-{id}","sessionId":"s1","cwd":"{cwd}","version":"2.1.330","message":{{"id":"msg-{id}","model":"{model}","stop_reason":"end_turn","usage":{{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":1000,"cache_creation_input_tokens":300,"cache_creation":{{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200}}}}}}}}"#
    )
}

/// Many of them, a second apart from the first of March on.
pub fn many(range: std::ops::Range<u32>) -> Vec<String> {
    range
        .map(|n| {
            let (day, hour) = (n / 86_400 + 1, n / 3600 % 24);
            let time = format!(
                "2026-03-{day:02}T{hour:02}:{:02}:{:02}.000",
                n / 60 % 60,
                n % 60
            );
            line(&time, &n.to_string(), OPUS, "/work/acme")
        })
        .collect()
}
