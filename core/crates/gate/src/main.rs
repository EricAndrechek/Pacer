//! `pacer-gate`: what agents start for `pacer gate` and `pacer status`, with the same words
//! (`core/docs/gate.md`, "The small program"). A session runs a gate before every step, and
//! most of what that cost was starting the whole program, which is large: tens of millions of
//! instructions before it read a word. This one hands what it was asked, and what it was started
//! with, to the daemon at its socket, which runs the command with the same code and says what it
//! wrote and how it ended (`POST /v1/run`, `core/docs/api.md`). It writes that, and ends as the
//! command did.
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
//!
//! No standard library, as the statusline step: a program that links it took 15 M
//! instructions to start on a Mac and do nothing, one that links only the C library 11 M
//! (`core/docs/cost.md`, "The gate"). So it has no heap either: what it sends, what it is told
//! and the paths it makes have a place each, of a size that is the most there can be
//! ([`Room`]). Built for use with `--profile gate`, and for Linux without a C library to load
//! (`--target …-linux-musl`). In a debug or test build the standard library is linked for the
//! code that unwinds a panic, and nothing else is different but for what tests are told.

#![no_std]
#![no_main]

#[cfg(panic = "unwind")]
extern crate std;

mod sys;
mod text;

use core::ffi::{CStr, c_char, c_int};

use sys::{PATH, Pipes, Socket, Variables, Words};
use text::Buf;

/// The variables that a gate and a status read, and those that say where everything is, the
/// zone, and whether anything is told of how it went: as `crates/pacer/src/gate/handed.rs`
/// has them, which its tests hold to this list. Each is handed on wherever it is set, and
/// so is every variable of tests (`PACER_TEST_…`).
const NAMES: [&str; 26] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_PROJECT_DIR",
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
    "PACE_FOLDER",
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

/// Those of them that name a folder that a session is in, which may be through a link. The
/// daemon looks at no path of whoever asks, so this says where each leads.
const FOLDERS: [&[u8]; 2] = [b"CLAUDE_PROJECT_DIR", b"PACE_FOLDER"];

/// Those of tests. What starts with [`OWN_TESTS`] is this program's alone, and not handed on.
const TESTS: &[u8] = b"PACER_TEST_";
const OWN_TESTS: &[u8] = b"PACER_TEST_GATE_";

/// The commands that the daemon runs. `wait` waits for hours, and stays with the whole program.
const TASKS: [&str; 2] = ["gate", "status"];

/// Their flags, as the whole program reads them (`gate/options.rs`): these alone, and not
/// `--help`, which the whole program writes, nor `--end-with-parent`, which is for `wait`,
const FLAGS: [&str; 4] = [
    "--no-refresh",
    "--through-next-pause",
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

/// For the daemon to take the connection and say that it runs the command, in milliseconds
/// from the moment it is asked, in all: it does in a few when it is not busy. As long as it
/// gives a look at the limits (`gate/look.rs`).
const HEAD_MS: u64 = 400;

/// For all of it, from the same moment: in that time the daemon runs the command, once it said
/// it would. A gate can wait for some seconds of its own: for the lock of its file (a second),
/// for limits that are not there yet (three, unless more tries are asked for, and the daemon
/// does not run one that could wait for more than 20), and for those of a login just switched to
/// or the request that tells what a session runs that was quiet (six for both). Run again, it would
/// wait as long once more, so this waits for it; one that has not ended by then is run by the whole
/// program, and the daemon writes nothing of its own after that (`gate/file.rs`).
const RUN_MS: u64 = 30_000;

/// Set for the whole program where it is looked for in `PATH`, as this one cannot tell where
/// it is itself: what is found there may be a script that starts this program again, which
/// then does not look there again.
const FROM_PATH: &CStr = c"PACER_GATE_FROM_PATH";

/// What a gate or a status writes is a few lines.
const LONGEST: usize = 1 << 20;

/// What the daemon takes of a request (`crates/daemon/src/commands.rs`): the words and a few
/// dozen variables. A longer one is run by the whole program.
const MOST_ASKED: usize = 256 * 1024;

/// For the head of the request, which goes in front of what it asks.
const HEAD_ROOM: usize = 128;

/// What is read of an answer at once: of its head, and after it.
const HEAD_PIECE: usize = 4096;
const PIECE: usize = 16 * 1024;

/// Where the whole program is: beside this one, as every install has it. In an app for a Mac
/// it is `pacerd`, as `Pacer` is the app there, which a Mac does not tell from `pacer`.
const WHOLE: [&str; 2] = ["pacerd", "pacer"];

/// Everything this program writes but its stack. Here and not on the stack, where it would be
/// cleared first: what is not used of it is never touched and costs nothing.
struct Room {
    request: [u8; HEAD_ROOM + MOST_ASKED],
    /// The most that is read before an answer is found too long.
    answer: [u8; LONGEST + PIECE],
    this: [u8; PATH],
    scratch: [u8; PATH],
    whole: [u8; PATH + 8],
}

static mut ROOM: Room = Room {
    request: [0; HEAD_ROOM + MOST_ASKED],
    answer: [0; LONGEST + PIECE],
    this: [0; PATH],
    scratch: [0; PATH],
    whole: [0; PATH + 8],
};

#[cfg(panic = "abort")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // Nothing here panics. If that were ever wrong: end, and the session goes on ungated.
    unsafe extern "C" {
        fn abort() -> !;
    }
    // SAFETY: takes nothing and does not return.
    unsafe { abort() }
}

#[unsafe(no_mangle)]
extern "C" fn main(_: c_int, words: *mut *const c_char, variables: *const *const c_char) -> c_int {
    // SAFETY: what the system gives `main` on Linux and on a Mac: its words, and its
    // variables, each a list of C strings that ends with a null pointer and lives as long as
    // the program. `main` is called once.
    let (words, variables) = unsafe { (Words::given(words), Variables::given(variables)) };
    let room = &raw mut ROOM;
    // SAFETY: the only place `ROOM` is named, in `main`, which runs once and on the only
    // thread: nothing else has it.
    let room = unsafe { &mut *room };
    let Room {
        request,
        answer,
        this,
        scratch,
        whole,
    } = room;
    let pipes = sys::ignore_broken_pipes();
    let whole = whole_program(words, variables, this, scratch, whole);
    let said = match &whole {
        Whole::Beside(_, file) => asked(words, variables, *file, request, answer, scratch),
        Whole::Unknown => Err("this program cannot tell where it is"),
        Whole::Missing => Err("no whole program beside this one"),
    };
    match said {
        Ok((said, code)) => {
            told(variables, &[b"ran"]);
            written(said);
            code.into()
        }
        Err(why) => {
            told(variables, &[b"whole: ", why.as_bytes()]);
            run_whole(&whole, words, variables, pipes, request)
        }
    }
}

/// Where the whole program is.
enum Whole<'a> {
    /// Beside this one: its path, and the device and number of its file.
    Beside(&'a CStr, (u64, u64)),
    /// This program cannot tell where it is itself: on Linux with no `/proc`, or where its
    /// file was replaced or taken away since it started; and there is none beside the path
    /// that it was started by.
    Unknown,
    /// Nowhere beside it.
    Missing,
}

/// What the daemon said, and how the command ended there; or why the whole program runs it.
/// `program` is the device and number of the whole program's file.
fn asked<'a>(
    words: Words,
    variables: Variables,
    program: (u64, u64),
    request: &mut [u8; HEAD_ROOM + MOST_ASKED],
    answer: &'a mut [u8; LONGEST + PIECE],
    scratch: &mut [u8; PATH],
) -> Result<(&'a [u8], u8), &'static str> {
    if !is_handed_on(words.iter().skip(1)) {
        return Err("not a command that is handed on");
    }
    let began = sys::now_ms();
    let head_by = began.saturating_add(patience(variables, b"PACER_TEST_GATE_HEAD_MS", HEAD_MS));
    let all_by = began.saturating_add(patience(variables, b"PACER_TEST_GATE_RUN_MS", RUN_MS));
    let mut path = [0; 256];
    let mut socket = Buf::new(&mut path);
    data_folder(variables, &mut socket).ok_or("no data folder")?;
    socket.join(b"pacer.sock");
    // One that does not fit is not one that the system connects to.
    let socket = socket.done().ok_or("no daemon")?;
    let line = match Socket::connect(socket, head_by.saturating_sub(sys::now_ms())) {
        Ok(line) => line,
        Err(sys::EAGAIN | sys::ETIMEDOUT) => return Err("the daemon did not answer in time"),
        Err(_) => return Err("no daemon"),
    };
    let (head, body) = request.split_at_mut(HEAD_ROOM);
    let body =
        asking(body, words, variables, program, scratch).ok_or("more than the daemon takes")?;
    // The head right before it, so that all of it is one piece to send.
    let mut said = [0; HEAD_ROOM];
    let mut start = Buf::new(&mut said);
    start.add(b"POST /v1/run HTTP/1.1\r\nHost: pacer\r\nContent-Length: ");
    start.number(body as u64).add(b"\r\n\r\n");
    let start = start.done().ok_or("more than the daemon takes")?;
    let at = HEAD_ROOM - start.len();
    let place = head.get_mut(at..).ok_or("more than the daemon takes")?;
    place.copy_from_slice(start);
    let sent = request.get(at..HEAD_ROOM + body).unwrap_or_default();

    // Before anything is sent: a Mac refuses to set it once the other end has closed, which a
    // daemon that is quick has done by the time the answer is read. There, all that it said is
    // here to be read, and nothing waits for longer than was set before.
    if !line.wait(false, head_by.saturating_sub(sys::now_ms())) {
        return Err("the daemon did not answer in time");
    }
    if !line.send(sent, head_by) {
        return Err("the daemon did not hear it");
    }
    let mut length = 0;
    let at = head_of(&line, answer, &mut length, head_by)?;
    loop {
        // Each read waits for what is left of the time, not for all of it again.
        let left = all_by.saturating_sub(sys::now_ms());
        if left == 0 {
            return Err("the daemon did not say all in time");
        }
        let _ = line.wait(false, left);
        let into = answer.get_mut(length..length + PIECE).unwrap_or_default();
        match line.receive(into) {
            Ok(0) => break,
            Ok(read) => length += read,
            Err(error) => return Err(broke(error, "the daemon did not say all in time")),
        }
        if length > LONGEST {
            return Err("more than a command says");
        }
    }
    let answer: &'a [u8] = answer;
    let said = answer.get(at..length).unwrap_or_default();
    let code = ended(said).ok_or("an answer cut short")?;
    Ok((said, code))
}

/// Reads until the end of the head of the answer, which says that the daemon runs it, into
/// `answer`, of which `length` is read, by the moment `by`: where the rest begins.
fn head_of(
    line: &Socket,
    answer: &mut [u8],
    length: &mut usize,
    by: u64,
) -> Result<usize, &'static str> {
    loop {
        if *length > 0 {
            let left = by.saturating_sub(sys::now_ms());
            if left == 0 {
                return Err("the daemon did not answer in time");
            }
            let _ = line.wait(false, left);
        }
        let into = answer.get_mut(*length..*length + HEAD_PIECE);
        let into = into.ok_or("an answer of another kind")?;
        let read = line.receive(into);
        let read = read.map_err(|error| broke(error, "the daemon did not answer in time"))?;
        if read == 0 {
            return Err("the daemon ended the connection");
        }
        *length += read;
        let seen = answer.get(..*length).unwrap_or_default();
        if let Some(at) = text::find(seen, b"\r\n\r\n") {
            return match seen.starts_with(b"HTTP/1.1 200 ") {
                true => Ok(at + 4),
                false => Err("the daemon does not run it"),
            };
        }
        if *length > HEAD_PIECE {
            return Err("an answer of another kind");
        }
    }
}

/// Why a read did not come: `late` where the time was up.
fn broke(error: sys::Errno, late: &'static str) -> &'static str {
    match error {
        sys::EAGAIN | sys::ETIMEDOUT => late,
        sys::ECONNRESET => "the connection was reset",
        _ => "the connection broke",
    }
}

/// Whether the daemon runs `words`: a gate or a status, with flags that both know.
fn is_handed_on(mut words: impl Iterator<Item = &'static [u8]>) -> bool {
    let Some(task) = words.next() else {
        return false;
    };
    if !TASKS.iter().any(|known| task == known.as_bytes()) {
        return false;
    }
    while let Some(flag) = words.next() {
        let Ok(flag) = core::str::from_utf8(flag) else {
            return false;
        };
        let is_valued = |name: &str| VALUED.contains(&name);
        match flag.split_once('=') {
            Some((name, _)) if is_valued(name) => {}
            None if is_valued(flag) => {
                // The next word is its value, whatever it is, as there; one that is missing
                // is said by the whole program.
                if words.next().is_none() {
                    return false;
                }
            }
            None if FLAGS.contains(&flag) => {}
            _ => return false,
        }
    }
    true
}

/// Where the socket is, into `into`: as the whole program finds its data folder
/// (`Locations`), or `None` where it would find none, or ask the system where the home folder
/// is.
fn data_folder(variables: Variables, into: &mut Buf) -> Option<()> {
    let value = |name: &[u8]| variables.get(name).map(CStr::to_bytes);
    let set = |name| value(name).filter(|value| !value.is_empty());
    if let Some(own) = set(b"PACER_DATA_DIR") {
        own.starts_with(b"/").then(|| into.add(own))?;
    } else if let Some(xdg) = value(b"XDG_DATA_HOME").filter(|path| path.starts_with(b"/")) {
        into.add(xdg).join(b"pacer");
    } else {
        into.add(set(b"HOME")?);
        into.join(match cfg!(target_os = "macos") {
            true => b"Library/Application Support/pacer-core",
            false => b".local/share/pacer",
        });
    }
    Some(())
}

/// What was asked, as the daemon reads it (`crates/daemon/src/commands.rs`), into `into`:
/// records that each end with a zero byte. Its length, or `None` where it does not fit.
fn asking(
    into: &mut [u8],
    words: Words,
    variables: Variables,
    (device, file): (u64, u64),
    scratch: &mut [u8; PATH],
) -> Option<usize> {
    let mut body = Buf::new(into);
    body.add(b"pacer-run 1").end();
    body.add(b"program ")
        .number(device)
        .add(b" ")
        .number(file)
        .end();
    body.add(b"pid ").number(sys::process().into()).end();
    body.add(b"parent ").number(sys::parent().into()).end();
    let before = body.length();
    body.add(b"folder ");
    match sys::folder(body.free()) {
        Ok(length) => {
            body.took(length);
            body.end();
        }
        Err(sys::ERANGE) => body.has_failed(),
        // As where the standard library says none, as when it was deleted.
        Err(_) => body.back_to(before),
    }
    body.add(b"names ");
    for (nth, name) in NAMES.iter().enumerate() {
        if nth > 0 {
            body.add(b" ");
        }
        body.add(name.as_bytes());
    }
    body.end();
    for word in words.iter().skip(1) {
        body.add(b"word ").add(word).end();
    }
    for (name, value) in variables.iter() {
        let Ok(text) = core::str::from_utf8(name) else {
            continue;
        };
        let is_of_tests = name.starts_with(TESTS) && !name.starts_with(OWN_TESTS);
        if NAMES.contains(&text) || is_of_tests {
            body.add(b"set ")
                .add(name)
                .add(b"=")
                .add(value.to_bytes())
                .end();
        }
        if FOLDERS.contains(&name)
            && let Some(real) = sys::real(value, scratch).filter(|real| *real != value.to_bytes())
        {
            body.add(b"real ").add(name).add(b"=").add(real).end();
        }
    }
    body.done().map(<[u8]>::len)
}

/// How the command ended, if `said` is its frames and its end, and nothing after that.
fn ended(said: &[u8]) -> Option<u8> {
    let mut rest = said;
    loop {
        let at = rest.iter().position(|byte| *byte == b'\n')?;
        let line = core::str::from_utf8(rest.get(..at)?).ok()?;
        rest = rest.get(at + 1..)?;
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

/// Writes what the command wrote, in its order: frames that [`ended`] has read whole.
fn written(said: &[u8]) {
    let mut rest = said;
    while let Some(at) = rest.iter().position(|byte| *byte == b'\n') {
        let (line, after) = rest.split_at(at);
        let after = after.get(1..).unwrap_or_default();
        let Some(space) = line.iter().position(|byte| *byte == b' ') else {
            break;
        };
        let (kind, length) = line.split_at(space);
        let Some(length) = text::number::<usize>(length.get(1..).unwrap_or_default()) else {
            break;
        };
        let Some(text) = after.get(..length) else {
            break;
        };
        rest = after.get(length..).unwrap_or_default();
        match kind {
            b"out" => sys::put(1, text),
            b"err" => sys::put(2, text),
            _ => break,
        }
    }
}

/// The whole program in the folder this one is in, as the system has it: through links,
/// which a Homebrew install and the Mac app's command folder are. With the device and number
/// of its file. Where the system does not say, the path that this one was started by tells: the
/// plugin's hook and the skill's script give a whole one. A name without a folder does not, as
/// it was looked for in `PATH`.
fn whole_program<'a>(
    words: Words,
    variables: Variables,
    this: &mut [u8; PATH],
    scratch: &mut [u8; PATH],
    into: &'a mut [u8; PATH + 8],
) -> Whole<'a> {
    if !is_unknown(variables)
        && let Some(this) = sys::this_program(this, scratch)
    {
        return beside(this, into).map_or(Whole::Missing, |(path, file)| Whole::Beside(path, file));
    }
    let named = words
        .name()
        .filter(|name| name.to_bytes().contains(&b'/'))
        .and_then(|name| sys::real(name, scratch));
    let found = named.and_then(|this| beside(this, into));
    found.map_or(Whole::Unknown, |(path, file)| Whole::Beside(path, file))
}

/// In a build for tests, whether a test has this program not know where it is.
fn is_unknown(variables: Variables) -> bool {
    cfg!(debug_assertions) && variables.get(b"PACER_TEST_GATE_UNKNOWN").is_some()
}

/// The whole program beside `this`, the file of this one.
fn beside<'a>(this: &[u8], into: &'a mut [u8; PATH + 8]) -> Option<(&'a CStr, (u64, u64))> {
    let at = this.iter().rposition(|byte| *byte == b'/')?;
    let folder = this.get(..at.max(1))?;
    let names = match is_in_an_app(folder) {
        true => &WHOLE[..1],
        false => &WHOLE[..],
    };
    // The one found is the last one written.
    let (mut found, mut end) = (None, 0);
    for name in names {
        let mut path = Buf::new(&mut into[..]);
        path.add(folder).join(name.as_bytes()).end();
        let Some(path) = path.done() else {
            continue;
        };
        end = path.len();
        let Ok(path) = CStr::from_bytes_with_nul(path) else {
            continue;
        };
        if path.to_bytes() == this {
            continue;
        }
        if let Some(file) = sys::file_at(path) {
            found = Some(file);
            break;
        }
    }
    let file = found?;
    let into: &'a [u8] = into;
    Some((CStr::from_bytes_with_nul(into.get(..end)?).ok()?, file))
}

/// Whether `folder` is the one of programs in an app for a Mac: `….app/Contents/MacOS`.
fn is_in_an_app(folder: &[u8]) -> bool {
    let Some(app) = folder.strip_suffix(b"/Contents/MacOS") else {
        return false;
    };
    let name = app.rsplit(|byte| *byte == b'/').next().unwrap_or_default();
    // As `Path::extension`: a name that is only the extension has none.
    name.len() > ".app".len() && name.ends_with(b".app")
}

/// Runs the whole program in place of this one: the same process, with the same words,
/// variables, folder and input. Where this one cannot tell where it is itself (Linux with no
/// `/proc`, and started by its name alone), the `pacer` in `PATH`, once: where it cannot be
/// marked that this was done, not at all. It comes back only if that could not be started, and
/// then this one says so, in `room`, and ends with 2, as a gate does without Pacer.
fn run_whole(
    whole: &Whole,
    words: Words,
    variables: Variables,
    pipes: Pipes,
    room: &mut [u8],
) -> c_int {
    let mut said = Buf::new(room);
    said.add("pace: no Pacer to ask — ".as_bytes());
    let program = match whole {
        Whole::Beside(path, _) => Some(*path),
        // Never this program, which is not named `pacer`; and only once.
        Whole::Unknown
            if variables.get(FROM_PATH.to_bytes()).is_none() && sys::set(FROM_PATH, c"1") =>
        {
            Some(c"pacer")
        }
        Whole::Unknown => {
            said.add(b"pacer-gate cannot tell where it is, and the pacer in PATH started it");
            None
        }
        Whole::Missing => {
            said.add(b"there is no pacer beside pacer-gate");
            None
        }
    };
    if let Some(whole) = program {
        let error = sys::exec(whole, words, pipes);
        let mut text = [0; 128];
        text::shown(&mut said, whole.to_bytes());
        said.add(b" could not be started: ");
        said.add(sys::error_text(error, &mut text));
        said.add(b" (os error ");
        if error < 0 {
            said.add(b"-");
        }
        said.number(error.unsigned_abs().into()).add(b")");
    }
    said.add(b". Proceeding ungated.\n");
    sys::put(2, said.done().unwrap_or_default());
    2
}

/// How long to wait: `usual`, or in a build for tests what a test says (`PACER_TEST_GATE_…`),
/// in milliseconds, as the whole program has it.
fn patience(variables: Variables, name: &[u8], usual: u64) -> u64 {
    #[cfg(debug_assertions)]
    if let Some(ms) = variables
        .get(name)
        .and_then(|ms| text::number(ms.to_bytes()))
    {
        return ms;
    }
    let _ = (variables, name);
    usual
}

/// For a test: whether the daemon ran it or the whole program does, and why, in the file that
/// `PACER_TEST_GATE_TOLD` names, with the memory of its own that was resident at the end, on
/// Linux, in kB.
#[cfg(debug_assertions)]
fn told(variables: Variables, what: &[&[u8]]) {
    let Some(file) = variables.get(b"PACER_TEST_GATE_TOLD") else {
        return;
    };
    let mut status = [0; 4096];
    let status = sys::read_file(c"/proc/self/status", &mut status);
    let resident = status
        .split(|byte| *byte == b'\n')
        .find_map(|line| line.strip_prefix(b"RssAnon:"))
        .map(|kb| {
            kb.trim_ascii()
                .strip_suffix(b"kB")
                .unwrap_or(kb)
                .trim_ascii()
        })
        .and_then(text::number::<u64>);
    let mut line = [0; 256];
    let mut said = Buf::new(&mut line);
    for part in what {
        said.add(part);
    }
    said.add(b"\t");
    match resident {
        Some(kb) => said.number(kb),
        None => said.add(b"-"),
    };
    said.add(b"\n");
    sys::append(file, said.done().unwrap_or_default());
}

#[cfg(not(debug_assertions))]
fn told(_: Variables, _: &[&[u8]]) {}
