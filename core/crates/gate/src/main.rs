//! `pacer-gate`: what agents start for `pacer gate` and `pacer status`, with the same words
//! (`core/docs/gate.md`, "The small program"). A session runs a gate before every step, and
//! most of what that cost was starting the whole program, which is large: tens of millions of
//! instructions before it read a word. This one is the standard library and nothing else. It
//! hands what it was asked, and what it was started with, to the daemon at its socket, which
//! runs the command with the same code and says what it wrote and how it ended (`POST /v1/run`,
//! `core/docs/api.md`). It writes that, and ends as the command did.
//!
//! Wherever that is not certain to come out as the whole program would have it, it runs the
//! whole program instead, in its place, with the same words, variables, folder and input: the
//! one beside it, which the daemon must be. No daemon, one that does not answer in time or
//! answers anything else, one of another build, words it does not hand on, places or a zone
//! that the daemon's are not: each is the whole program's, which says the same.
//!
//! What the daemon wrote is written only once all of it has come. If the connection breaks
//! after the daemon began, the whole program runs the command once more, which is safe: a
//! gate writes its verdict whole, in place of the one before, and a status writes nothing but
//! that.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::time::Duration;

/// The variables that a gate and a status read, and those that say where everything is, the
/// zone, and whether anything is told of how it went: as `crates/pacer/src/gate/handed.rs`
/// has them, which its tests hold to this list. Each is handed on wherever it is set, and
/// so is every variable of tests (`PACER_TEST_…`).
const NAMES: [&str; 24] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CONFIG_DIR",
    "DO_NOT_TRACK",
    "HOME",
    "PACER_ASKED_BY",
    "PACER_CONFIG_DIR",
    "PACER_DATA_DIR",
    "PACER_PACING",
    "PACER_TELEMETRY",
    "PACE_ACCOUNT",
    "PACE_BEGAN",
    "PACE_END_WITH_PARENT",
    "PACE_MARGIN",
    "PACE_MODEL",
    "PACE_OWN_LOGIN",
    "PACE_RESUME_HEADROOM",
    "PACE_RETRIES",
    "PACE_ROTATION",
    "PACE_RUN",
    "PACE_STATE",
    "PACE_WAIT_ANSWERED",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// Those of tests. What starts with [`OWN_TESTS`] is this program's alone, and not handed on.
const TESTS: &str = "PACER_TEST_";
const OWN_TESTS: &str = "PACER_TEST_GATE_";

/// The commands that the daemon runs. `wait` waits for hours, and stays with the whole program.
const TASKS: [&str; 2] = ["gate", "status"];

/// Their flags, as the whole program reads them (`gate/options.rs`): these alone,
const FLAGS: [&str; 7] = [
    "-h",
    "--help",
    "--no-refresh",
    "--through-next-pause",
    "--end-with-parent",
    "--until-pause",
    "--hold",
];

/// and these, with a value in the next word or after `=`.
const VALUED: [&str; 14] = [
    "--cap",
    "--margin",
    "--eta",
    "--window",
    "--model",
    "--resume-headroom",
    "--account",
    "--interval",
    "--max-wait",
    "--max-age",
    "--retries",
    "--switch-grace",
    "--state",
    "--pacing",
];

/// For the daemon to say that it runs the command: it does in a few milliseconds when it is
/// not busy. As long as it gives a look at the limits (`gate/look.rs`).
const HEAD: Duration = Duration::from_millis(400);

/// For it to run the command, once it said it would. A gate can wait for some seconds of its
/// own: for the lock of its file (a second), for limits that are not there yet (three), for
/// those of a login just switched to (five). Run again, it would wait as long once more, so
/// this waits for it; one that has not ended by then is run by the whole program.
const RUN: Duration = Duration::from_secs(30);

/// What a gate or a status writes is a few lines.
const LONGEST: usize = 1 << 20;

/// Where the whole program is: beside this one, as every install has it. In an app for a Mac
/// it is `pacerd`, as `Pacer` is the app there, which a Mac does not tell from `pacer`.
const WHOLE: [&str; 2] = ["pacerd", "pacer"];

fn main() {
    let words: Vec<OsString> = env::args_os().collect();
    let all: Vec<(OsString, OsString)> = env::vars_os().collect();
    let variable = |name: &str| {
        let found = all.iter().find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_os_str())
    };
    let whole = whole_program();
    let said = match &whole {
        Some(whole) => asked(&words, &all, whole, &variable),
        None => Err("no whole program beside this one"),
    };
    match said {
        Ok((said, code)) => {
            told(&variable, "ran");
            process::exit(written(&said, code));
        }
        Err(why) => {
            told(&variable, &format!("whole: {why}"));
            run_whole(whole.as_deref(), &words)
        }
    }
}

/// What the daemon said, and how the command ended there; or why the whole program runs it.
fn asked<'a>(
    words: &[OsString],
    all: &[(OsString, OsString)],
    whole: &Path,
    variable: &impl Fn(&str) -> Option<&'a OsStr>,
) -> Result<(Vec<u8>, u8), &'static str> {
    if !is_handed_on(words.get(1..).unwrap_or_default()) {
        return Err("not a command that is handed on");
    }
    let data = data_folder(variable).ok_or("no data folder")?;
    let mut line = UnixStream::connect(data.join("pacer.sock")).map_err(|_| "no daemon")?;
    let about = fs::metadata(whole).map_err(|_| "no whole program")?;
    let body = request(words, all, (about.dev(), about.ino()));
    let mut sent = format!(
        "POST /v1/run HTTP/1.1\r\nHost: pacer\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    sent.extend_from_slice(&body);
    let unsaid = |_| "the daemon did not hear it";
    let patience = |name, usual| trial(variable, name).map_or(usual, Duration::from_millis);
    // Before anything is sent: a Mac refuses to set it once the other end has closed, which a
    // daemon that is quick has done by the time the answer is read.
    line.set_write_timeout(Some(HEAD)).map_err(unsaid)?;
    let late = |_| "the daemon did not answer in time";
    line.set_read_timeout(Some(patience("HEAD_MS", HEAD)))
        .map_err(late)?;
    line.write_all(&sent).map_err(unsaid)?;
    let mut answer = Vec::with_capacity(4096);
    let at = head(&mut line, &mut answer)?;
    // Where the other end has closed already, all that it said is here to be read: whatever
    // the system says of this, nothing waits for longer than it did for the head.
    let _ = line.set_read_timeout(Some(patience("RUN_MS", RUN)));
    let timed = |error: io::Error| broke(&error, "the daemon did not say all in time");
    let mut piece = [0; 16 * 1024];
    loop {
        match read(&mut line, &mut piece).map_err(timed)? {
            0 => break,
            read => answer.extend_from_slice(&piece[..read]),
        }
        if answer.len() > LONGEST {
            return Err("more than a command says");
        }
    }
    let said = answer.split_off(at);
    let code = ended(&said).ok_or("an answer cut short")?;
    Ok((said, code))
}

/// Reads until the end of the head of the answer, which says that the daemon runs it: where
/// the rest begins.
fn head(line: &mut UnixStream, answer: &mut Vec<u8>) -> Result<usize, &'static str> {
    let late = |error: io::Error| broke(&error, "the daemon did not answer in time");
    let mut piece = [0; 4096];
    loop {
        let read = read(line, &mut piece).map_err(late)?;
        if read == 0 {
            return Err("the daemon ended the connection");
        }
        answer.extend_from_slice(&piece[..read]);
        if let Some(at) = answer.windows(4).position(|four| four == b"\r\n\r\n") {
            return match answer.starts_with(b"HTTP/1.1 200 ") {
                true => Ok(at + 4),
                false => Err("the daemon does not run it"),
            };
        }
        if answer.len() > 4096 {
            return Err("an answer of another kind");
        }
    }
}

/// One read, again where a signal broke it off.
fn read(line: &mut UnixStream, piece: &mut [u8]) -> io::Result<usize> {
    loop {
        match line.read(piece) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            done => return done,
        }
    }
}

/// Why a read did not come: `late` where the time was up.
fn broke(error: &io::Error, late: &'static str) -> &'static str {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => late,
        io::ErrorKind::ConnectionReset => "the connection was reset",
        _ => "the connection broke",
    }
}

/// Whether the daemon runs `words`: a gate or a status, with flags that both know.
fn is_handed_on(words: &[OsString]) -> bool {
    let Some((task, flags)) = words.split_first() else {
        return false;
    };
    if !TASKS.iter().any(|known| task == *known) {
        return false;
    }
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        let Some(flag) = flag.to_str() else {
            return false;
        };
        let is_valued = |name: &str| VALUED.contains(&name);
        match flag.split_once('=') {
            Some((name, _)) if is_valued(name) => {}
            None if is_valued(flag) => {
                // The next word is its value, whatever it is, as there; one that is missing
                // is said by the whole program.
                if flags.next().is_none() {
                    return false;
                }
            }
            None if FLAGS.contains(&flag) => {}
            _ => return false,
        }
    }
    true
}

/// Where the socket is: as the whole program finds its data folder (`Locations`), or `None`
/// where it would find none, or ask the system where the home folder is.
fn data_folder<'a>(variable: &impl Fn(&str) -> Option<&'a OsStr>) -> Option<PathBuf> {
    let set = |name| variable(name).filter(|value| !value.is_empty());
    if let Some(own) = set("PACER_DATA_DIR") {
        let own = PathBuf::from(own);
        return own.is_absolute().then_some(own);
    }
    let xdg = variable("XDG_DATA_HOME").map(PathBuf::from);
    if let Some(xdg) = xdg.filter(|path| path.is_absolute()) {
        return Some(xdg.join("pacer"));
    }
    let home = PathBuf::from(set("HOME")?);
    Some(match cfg!(target_os = "macos") {
        true => home.join("Library/Application Support/pacer-core"),
        false => home.join(".local/share/pacer"),
    })
}

/// What was asked, as the daemon reads it (`crates/daemon/src/commands.rs`): records that
/// each end with a zero byte.
fn request(words: &[OsString], all: &[(OsString, OsString)], program: (u64, u64)) -> Vec<u8> {
    let mut body = Vec::with_capacity(2048);
    let mut record = |parts: &[&[u8]]| {
        parts.iter().for_each(|part| body.extend_from_slice(part));
        body.push(0);
    };
    record(&[b"pacer-run 1"]);
    let (device, file) = program;
    record(&[format!("program {device} {file}").as_bytes()]);
    record(&[format!("pid {}", process::id()).as_bytes()]);
    record(&[format!("parent {}", std::os::unix::process::parent_id()).as_bytes()]);
    if let Ok(folder) = env::current_dir() {
        record(&[b"folder ", folder.as_os_str().as_bytes()]);
    }
    record(&[b"names ", NAMES.join(" ").as_bytes()]);
    for word in words.iter().skip(1) {
        record(&[b"word ", word.as_bytes()]);
    }
    for (name, value) in all {
        let Some(name) = name.to_str() else { continue };
        let is_of_tests = name.starts_with(TESTS) && !name.starts_with(OWN_TESTS);
        if NAMES.contains(&name) || is_of_tests {
            record(&[b"set ", name.as_bytes(), b"=", value.as_bytes()]);
        }
    }
    body
}

/// How the command ended, if `said` is its frames and its end, and nothing after that.
fn ended(said: &[u8]) -> Option<u8> {
    let mut rest = said;
    loop {
        let at = rest.iter().position(|byte| *byte == b'\n')?;
        let line = std::str::from_utf8(&rest[..at]).ok()?;
        rest = &rest[at + 1..];
        let (kind, number) = line.split_once(' ')?;
        match kind {
            "out" | "err" => {
                let length: usize = number.parse().ok()?;
                rest = rest.get(length..)?;
            }
            "exit" if rest.is_empty() => return number.parse().ok(),
            _ => return None,
        }
    }
}

/// Writes what the command wrote, in its order: the code to end with.
fn written(said: &[u8], code: u8) -> i32 {
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    let mut rest = said;
    while let Some(at) = rest.iter().position(|byte| *byte == b'\n') {
        let line = String::from_utf8_lossy(&rest[..at]).into_owned();
        rest = &rest[at + 1..];
        let Some((kind, length)) = line.split_once(' ') else {
            break;
        };
        let Ok(length) = length.parse::<usize>() else {
            break;
        };
        let Some(text) = rest.get(..length) else {
            break;
        };
        rest = &rest[length..];
        // Where nobody reads any more, the command ends as it does: it does not see that.
        let _ = match kind {
            "out" => out.write_all(text).and_then(|()| out.flush()),
            "err" => err.write_all(text).and_then(|()| err.flush()),
            _ => break,
        };
    }
    i32::from(code)
}

/// The whole program in the folder this one is in, as the system has it: through links,
/// which a Homebrew install and the Mac app's command folder are.
fn whole_program() -> Option<PathBuf> {
    let this = env::current_exe().ok()?.canonicalize().ok()?;
    let folder = this.parent()?;
    let is_in_an_app = folder.ends_with("Contents/MacOS")
        && folder
            .parent()
            .and_then(Path::parent)
            .and_then(Path::extension)
            .is_some_and(|extension| extension == "app");
    let names = if is_in_an_app {
        &WHOLE[..1]
    } else {
        &WHOLE[..]
    };
    let found = names.iter().map(|name| folder.join(name));
    found
        .into_iter()
        .find(|path| *path != this && path.is_file())
}

/// Runs the whole program in place of this one: the same process, with the same words,
/// variables, folder and input. It comes back only if that could not be started.
// The one program that this one starts, and only in its own place.
#[allow(clippy::disallowed_methods)]
fn run_whole(whole: Option<&Path>, words: &[OsString]) -> ! {
    let not = match whole {
        Some(whole) => {
            let words = words.get(1..).unwrap_or_default();
            let error = Command::new(whole).args(words).exec();
            format!("{} could not be started: {error}", whole.display())
        }
        None => "there is no pacer beside pacer-gate".to_owned(),
    };
    let _ = writeln!(
        io::stderr(),
        "pace: no Pacer to ask — {not}. Proceeding ungated."
    );
    process::exit(2)
}

/// What a test says to this program (`PACER_TEST_GATE_…`), in milliseconds; only in a build
/// for tests, as the whole program has it.
fn trial<'a>(variable: &impl Fn(&str) -> Option<&'a OsStr>, name: &str) -> Option<u64> {
    let is_for_tests = cfg!(debug_assertions);
    let value = is_for_tests.then(|| variable(&format!("{OWN_TESTS}{name}")))??;
    value.to_str()?.parse().ok()
}

/// For a test: whether the daemon ran it or the whole program does, and why, in the file that
/// `PACER_TEST_GATE_TOLD` names, with the memory of its own that was resident at the end, on
/// Linux, in kB.
fn told<'a>(variable: &impl Fn(&str) -> Option<&'a OsStr>, what: &str) {
    let file = variable("PACER_TEST_GATE_TOLD").filter(|_| cfg!(debug_assertions));
    let Some(file) = file else { return };
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let resident = status
        .lines()
        .find_map(|line| line.strip_prefix("RssAnon:"));
    let resident = resident.and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse().ok());
    let resident: Option<u64> = resident;
    let line = match resident {
        Some(kb) => format!("{what}\t{kb}\n"),
        None => format!("{what}\t-\n"),
    };
    let opened = fs::OpenOptions::new().create(true).append(true).open(file);
    let _ = opened.and_then(|mut file| file.write_all(line.as_bytes()));
}
