//! A home folder with invented work in it, and the real program run in it.

// These tests start the program and wait, each file of them uses a part of this, and
// a helper that fails is a failed test.
#![allow(clippy::disallowed_methods, dead_code, clippy::unwrap_used)]

pub mod apps;
pub mod history;
pub mod limits;
#[cfg(feature = "online")]
pub mod makers;
pub mod ports;

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

pub const OPUS: &str = "claude-opus-4-5-20251101";

pub const PACER: &str = env!("CARGO_BIN_EXE_pacer");

/// The small program that agents start for a gate and a status (`crates/gate`), beside the
/// whole one, where every install has it. `cargo test --workspace` builds it there; a test of
/// this package alone does not.
pub fn small_program() -> PathBuf {
    let path = Path::new(PACER).with_file_name("pacer-gate");
    assert!(
        path.is_file(),
        "{} is not there: build it first, with cargo build -p pacer-gate",
        path.display()
    );
    path
}

/// Port 1 of this computer, where nobody answers.
const NOWHERE: &str = "http://127.0.0.1:1";

/// Removed when the test is done.
pub struct Home(PathBuf, &'static str);

impl Home {
    pub fn new() -> Self {
        Self::with_data("data")
    }

    /// With another name for the folder where the store is.
    pub fn with_data(data: &'static str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        // For the stand-in `launchctl` (beside the tests): a service that it keeps running ends
        // with the process that made its home, however that ended, and not only at a bootout.
        // Beside the home and not in it: tests compare what is in a home before and after.
        let path = path.canonicalize().unwrap();
        fs::write(pid_file(&path), std::process::id().to_string()).unwrap();
        Self(path, data)
    }

    pub fn path(&self, inside: &str) -> PathBuf {
        self.0.join(inside)
    }

    /// Where the store of this home is.
    pub fn data(&self) -> PathBuf {
        self.path(self.1)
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
        self.command_of(Path::new(PACER), line)
    }

    /// The same with a copy of the program.
    pub fn command_of(&self, program: &Path, line: &str) -> Command {
        let mut command = Command::new(program);
        command
            .args(line.split_whitespace())
            .env_clear()
            .env("HOME", &self.0)
            .env("PACER_DATA_DIR", self.data())
            // Never the settings file of whoever runs the tests.
            .env("PACER_CONFIG_DIR", self.data())
            .env("TZ", "UTC")
            // Nobody is there: no test reaches a server, whatever login it has made up.
            .env("ALL_PROXY", NOWHERE)
            .stdin(Stdio::null());
        command.env("PATH", path());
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

    /// Runs git in `folder`.
    pub fn git(&self, folder: &Path, words: &str) {
        let mut git = Command::new("git");
        let git = git.args(words.split(' ')).current_dir(folder);
        let git = git.env("HOME", &self.0).env("GIT_CONFIG_NOSYSTEM", "1");
        assert!(git.status().unwrap().success(), "git {words}");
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
        let left = self.end_services();
        // Every folder of the home, as a test may have closed any: what cannot be written in
        // cannot be removed, and stays in the temp folder.
        #[cfg(unix)]
        writable(&self.0, true);
        let _ = fs::remove_dir_all(&self.0);
        let _ = fs::remove_file(pid_file(&self.0));
        // Not while another failure unwinds: that one is what to read.
        assert!(
            left.is_empty() || std::thread::panicking(),
            "the test ended with services of the stand-in launchctl still in its home (taken out \
             now, but a test is to do that itself): {left:?}"
        );
    }
}

impl Home {
    /// Takes out what a test left in the stand-in `launchctl`'s launchd, and waits for the end
    /// of each service's loop: one that is left restarts its daemon for ever. The labels of
    /// those it had to take out.
    fn end_services(&self) -> Vec<String> {
        let launchctl = self.0.join("bin/launchctl");
        let labels: Vec<String> = fs::read_dir(self.0.join("bin/launchd"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|it| it.path().is_dir())
            .map(|it| it.file_name().to_string_lossy().into_owned())
            .collect();
        for label in &labels {
            let _ = Command::new(&launchctl)
                .args(["bootout", &format!("gui/{}/{label}", uid())])
                .output();
        }
        let start = Instant::now();
        while labels
            .iter()
            .any(|it| self.0.join("bin/launchd").join(it).exists())
            && start.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(20));
        }
        labels
    }
}

/// Where the pid of the test is for the stand-in `launchctl`: `<home>.pid`.
fn pid_file(home: &Path) -> PathBuf {
    let mut name = home.as_os_str().to_owned();
    name.push(".pid");
    name.into()
}

/// The user id, as `launchctl` words the domain of a service.
fn uid() -> String {
    let id = Command::new("id").arg("-u").output().unwrap();
    String::from_utf8(id.stdout).unwrap().trim().to_owned()
}

/// Of who runs the tests, for git. Not where they have a Pacer themselves: it is another
/// program than the one that is tried here, and `setup` and `doctor` say so.
fn path() -> OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&path).filter(|it| !it.join("pacer").exists());
    std::env::join_paths(folders).unwrap()
}

/// Puts a copy of `program` at `at`, to be started there. `cp` does it, as this process must
/// never have the copy open for writing: one that another test starts at that moment has all
/// that is open here too, until it runs, and Linux starts no program that somebody may still
/// be writing.
pub fn put_program(program: &Path, at: &Path) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    let copied = Command::new("cp").args([program, at]).status();
    assert!(copied.unwrap().success());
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

/// A line of the daemon's log without the time that starts it.
pub fn untimed(line: &str) -> &str {
    let time = line.split_once(' ');
    let is_time = |time: &str| {
        let bytes = time.as_bytes();
        bytes.len() == 24 && bytes[4] == b'-' && bytes[10] == b'T' && bytes[23] == b'Z'
    };
    time.filter(|(time, _)| is_time(time))
        .map_or(line, |(_, rest)| rest)
}

/// `pacer daemon`, answering. Killed at the latest when the test is done.
pub struct Daemon {
    pub process: Child,
    pub socket: PathBuf,
    /// What it wrote since it answers.
    log: Option<BufReader<ChildStderr>>,
}

impl Daemon {
    pub fn start(home: &Home) -> Self {
        Self::of(Path::new(PACER), home)
    }

    /// The same of a copy of the program.
    pub fn of(program: &Path, home: &Home) -> Self {
        Self::started(home.command_of(program, "daemon"), home)
    }

    /// With a command that has more to it.
    pub fn started(command: Command, home: &Home) -> Self {
        let mut daemon = Self::spawned(command, home);
        let line = daemon.line();
        assert!(line.starts_with("Answering at "), "{line}");
        daemon
    }

    /// Of a command that tells Pacer's makers, which says so before it answers.
    pub fn telling(command: Command, home: &Home) -> Self {
        let mut daemon = Self::spawned(command, home);
        while !daemon.line().starts_with("Answering at ") {}
        daemon
    }

    fn spawned(mut command: Command, home: &Home) -> Self {
        let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
        let log = BufReader::new(process.stderr.take().unwrap());
        Self {
            process,
            socket: home.data().join("pacer.sock"),
            log: Some(log),
        }
    }

    /// The next line of its log, which must come.
    fn line(&mut self) -> String {
        let mut line = String::new();
        let read = self.log.as_mut().unwrap().read_line(&mut line).unwrap();
        assert_ne!(read, 0, "the log ended");
        untimed(&line).to_owned()
    }

    /// The body of the answer, which must be one.
    pub fn get(&self, path: &str) -> String {
        let answer = self.ask(&format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"));
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n"), "{path}: {answer}");
        body.to_owned()
    }

    pub fn json(&self, path: &str) -> Value {
        serde_json::from_str(&self.get(path)).unwrap()
    }

    /// Whatever comes back for exactly this.
    pub fn ask(&self, request: &str) -> String {
        let mut line = UnixStream::connect(&self.socket).unwrap();
        let _ = line.write_all(request.as_bytes());
        let mut answer = String::new();
        // An answer to a request that was not read to its end ends like this on Linux.
        let _ = line.read_to_string(&mut answer);
        answer
    }

    pub fn wait_until_up_to_date(&self) {
        // The transcripts are read last.
        let is_last = |source: &Value| source.as_str().unwrap().contains("/transcript ");
        wait_for("everything to be read", || {
            let about = self.json("/");
            about["upToDate"].as_array().unwrap().iter().any(is_last)
        });
    }

    /// In a home where nobody signed in. That is news about limits, once.
    pub fn wait_until_it_looked_for_logins(&self) {
        wait_for("word of who is signed in", || {
            self.json("/v1/snapshot")["dataSource"]["trouble"].is_object()
        });
    }

    pub fn signal(&self, signal: &str) {
        let process = self.process.id().to_string();
        let sent = Command::new("kill").args([signal, &process]).status();
        assert!(sent.unwrap().success());
    }

    /// What it wrote to its log up to the line with `what` in it, which has to come within a
    /// minute.
    pub fn log_until(&mut self, what: &str) -> String {
        let (mut log, what) = (self.log.take().unwrap(), what.to_owned());
        let (tell, told) = mpsc::channel();
        thread::spawn(move || {
            let mut lines = String::new();
            let mut line = String::new();
            while log.read_line(&mut line).is_ok_and(|length| length > 0) {
                lines.push_str(untimed(&line));
                line.clear();
                if lines.contains(&what) {
                    let _ = tell.send((log, lines));
                    return;
                }
            }
        });
        let (log, lines) = told.recv_timeout(Duration::from_secs(60)).unwrap();
        self.log = Some(log);
        lines
    }

    /// Everything it wrote to its log since it answers, but what each says in a home where
    /// nobody signed in, and its memory. It must have ended.
    pub fn log(&mut self) -> String {
        let mut log = String::new();
        let mut rest = self.log.take().unwrap();
        rest.read_to_string(&mut log).unwrap();
        let lines = log.split_inclusive('\n').map(untimed);
        lines
            .filter(|line| !line.starts_with("No login of Claude Code's is in a file here"))
            // Said at the start and then every hour, whatever else there is to say.
            .filter(|line| !line.starts_with("Memory: "))
            .collect()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Fails after half a minute, which is for a build for tests on a busy machine.
pub fn wait_for(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no sign of {what}"
        );
        thread::sleep(Duration::from_millis(10));
    }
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
            // A link is not changed: it may lead out of the folder.
            Ok(kind) if kind.is_symlink() => {}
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
