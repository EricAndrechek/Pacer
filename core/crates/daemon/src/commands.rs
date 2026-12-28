//! Commands of this computer's own, run here for the small program that a session starts
//! instead of the whole one (`pacer-gate`, `POST /v1/run` in `core/docs/api.md`). Every
//! session runs `pacer gate` before each step and `pacer status` more often, and most of
//! what the whole program costs is starting: it is large. The small one says what it was
//! asked and what it was started with, and this runs the command as the program would, with
//! what it says, and hands back what it wrote and how it ended.
//!
//! Only at the socket, and only for the user this daemon runs as, by what the system says of
//! the other end. Whatever cannot be run here as it would run there is refused, and the small
//! program then runs the whole one, which says the same.
//!
//! What was asked, in the body, is records that each end with a zero byte: a word, a space and
//! what it says, which is any bytes but that one. Programs are given no zero byte in their
//! words or their variables either.
//!
//! ```text
//! pacer-run 1                  the first: what kind of request, and its version
//! program DEVICE NUMBER        the file of the whole program that it would run instead
//! pid N, parent N              its process, and the one that started it
//! folder PATH                  the folder it was started in
//! names NAME NAME …            the variables that it hands on where they are set
//! word W                       each word after the program's name, in their order
//! set NAME=VALUE               each of those variables that is set
//! real NAME=PATH               where the folder that such a variable names leads, if that is
//!                              another path than it says
//! ```
//!
//! The answer is a head that says that it runs, at once, and once it is done what it wrote to
//! each stream in the order it wrote it, and its end: `out LENGTH\n` and as many bytes, `err
//! LENGTH\n` and as many, and last `exit CODE\n`. Anything else is no answer, and the small
//! program runs the whole one.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::http::{self, Line, Request};
use crate::hub::Hub;
use crate::routes::{Reply, pairs};

/// The first record of a request that this daemon understands.
pub const KIND: &str = "pacer-run 1";

/// What is said at once of a command that runs.
const BEGINS: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n";

/// A request is the words and a few dozen variables: more is something else.
const LONGEST_ASKED: usize = 256 * 1024;

/// The most of an answer, its head with it, that the small program reads (`crates/gate`,
/// `LONGEST`). It runs a command whose answer is longer by itself, and that run is the one
/// that counts: so a longer one is not sent, and not counted here.
pub const LONGEST_SAID: usize = 1 << 20;

/// So many run at once at the most. One that comes then runs the whole program itself. Each
/// takes a thread that answers, and a gate that reads the store asks this daemon at its
/// socket for a part of that: fewer than the door's places, so that there is one for each.
const MOST_RUNNING: usize = 16;

const ONLY_OWNER: &str = "A command is run here for the user this daemon runs as alone\n";
const NOBODY_RUNS: &str = "This daemon runs no commands\n";
const BUSY: &str = "Too many commands run here now: run this one yourself\n";
const FELL_OVER: &str = "The command went wrong here: run it yourself\n";

/// Answers a look that is asked with the first, for one that waits its turn no longer than the
/// second.
pub type Look<'a> = dyn Fn(&str, Duration) -> Option<String> + 'a;

/// Who runs a command that is handed on: the program that the daemon is.
pub trait Commands: Send + Sync {
    /// Whether whoever is at the other end of `socket` is the user this daemon runs as, by
    /// what the system says of it.
    fn is_owners(&self, socket: &std::os::unix::net::UnixStream) -> bool;

    /// Runs what `asked` says as the program would run it, if it can be run here as it would
    /// run there. `look` answers a look at the limits as `/v1/look` would, at once, or not at
    /// all where others are asked for longer than it is given. `caller`
    /// is told that it runs, once, before it does, and says whether it is still there.
    fn run(&self, asked: &Asked, look: &Look<'_>, caller: &mut dyn Caller) -> Result<Ran, NotHere>;

    /// What it ran was told to whoever asked, whole. Only then is it a run: where the
    /// connection ends before that, whoever asked runs it again by itself, and that one is the
    /// run that counts.
    fn told(&self, asked: &Asked, ran: &Ran);
}

/// Whoever asked for a command, at the other end of its connection.
pub trait Caller {
    /// Tells it that the command runs, once, before it does: `false` when nobody is there to
    /// hear it, and then it does not run.
    fn begins(&mut self) -> bool;

    /// Whether it has closed its end since: it runs the command again by itself then, and
    /// whatever this run would still write would come after what that one wrote.
    fn is_gone(&mut self) -> bool;
}

/// What a small program says it was asked and started with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    /// Device and number of the file of the whole program that it would run instead.
    pub program: (u64, u64),
    pub pid: u32,
    pub parent: Option<u32>,
    /// Where it was started.
    pub folder: OsString,
    /// The variables it hands on wherever they are set, which are all that it looked for.
    pub names: Vec<String>,
    /// Its words, after its own name.
    pub words: Vec<OsString>,
    /// Those of [`Self::names`] that are set, with what they say.
    pub variables: Vec<(String, OsString)>,
    /// Where the folders lead that some of them name, once their links are followed: whoever
    /// asked looked there, and this daemon does not.
    pub real: Vec<(String, OsString)>,
}

impl Asked {
    /// What `body` says, or why it says nothing that this daemon understands.
    pub fn read(body: &[u8]) -> Result<Self, &'static str> {
        let mut records = body.split(|byte| *byte == 0);
        if records.next() != Some(KIND.as_bytes()) {
            return Err("Not a request of this kind or version\n");
        }
        // The end of the last record is the end of the body.
        if body.last() != Some(&0) {
            return Err("A request ends with its last record\n");
        }
        let mut asked = Self::default();
        let (mut has_program, mut has_pid) = (false, false);
        for record in records.filter(|record| !record.is_empty()) {
            let at = record.iter().position(|byte| *byte == b' ');
            let (word, said) = match at {
                Some(at) => (&record[..at], &record[at + 1..]),
                None => (record, &[][..]),
            };
            let text = || std::str::from_utf8(said).map_err(|_| "A record that is no text\n");
            let number = |text: &str| text.parse::<u64>().map_err(|_| "A number that is none\n");
            match word {
                b"program" => {
                    let (device, file) = text()?.split_once(' ').ok_or("No program\n")?;
                    asked.program = (number(device)?, number(file)?);
                    has_program = true;
                }
                b"pid" => {
                    asked.pid = u32::try_from(number(text()?)?).map_err(|_| "No process\n")?;
                    has_pid = true;
                }
                b"parent" => {
                    asked.parent =
                        Some(u32::try_from(number(text()?)?).map_err(|_| "No parent\n")?);
                }
                b"folder" => asked.folder = OsString::from_vec(said.to_vec()),
                b"names" => {
                    let names = text()?.split(' ').filter(|name| !name.is_empty());
                    asked.names = names.map(str::to_owned).collect();
                }
                b"word" => asked.words.push(OsString::from_vec(said.to_vec())),
                b"set" | b"real" => {
                    let at = said
                        .iter()
                        .position(|byte| *byte == b'=')
                        .ok_or("No value\n")?;
                    let name =
                        std::str::from_utf8(&said[..at]).map_err(|_| "A name that is no text\n")?;
                    let value = OsString::from_vec(said[at + 1..].to_vec());
                    let into = match word {
                        b"set" => &mut asked.variables,
                        _ => &mut asked.real,
                    };
                    into.push((name.to_owned(), value));
                }
                // A newer program may say more, which this one does not need.
                _ => {}
            }
        }
        if !has_program || !has_pid {
            return Err("A request says its program and its process\n");
        }
        Ok(asked)
    }

    /// The variable `name` as it was handed on: `None` where it was not set. Of one that is
    /// there twice, the first, as `getenv` finds it, and the small program with it.
    pub fn variable(&self, name: &str) -> Option<&OsString> {
        let found = self.variables.iter().find(|(set, _)| set == name);
        found.map(|(_, value)| value)
    }
}

/// What the command wrote, in the order it wrote it, and how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    pub said: Vec<(Stream, Vec<u8>)>,
    pub code: u8,
    /// How long it took, from being asked to the end, in milliseconds.
    pub took: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// Why a command is not run here, with the status of the answer that says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotHere {
    pub status: u16,
    pub why: String,
}

impl NotHere {
    /// It can be run, only not here: another program, other places, another zone.
    pub fn elsewhere(why: impl Into<String>) -> Self {
        Self {
            status: 409,
            why: why.into(),
        }
    }
}

/// How many commands run now.
#[derive(Default)]
pub(crate) struct Running(AtomicUsize);

/// One of them, until it is dropped.
struct One<'a>(&'a AtomicUsize);

impl Running {
    fn take(&self) -> Option<One<'_>> {
        let before = self.0.fetch_add(1, Ordering::Relaxed);
        let one = One(&self.0);
        (before < MOST_RUNNING).then_some(one)
    }
}

impl Drop for One<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Answers `POST /v1/run`, which came through the socket.
pub(crate) fn answer(line: &mut dyn Line, hub: &Hub, request: &mut Request) -> io::Result<()> {
    let refuse = |line: &mut dyn Line, request: &Request, status: u16, why: &str| {
        http::hear_out(line, hub.clock(), request);
        http::write(line, &Reply::text(status, why))
    };
    let Some(commands) = hub.commands() else {
        return refuse(line, request, 404, NOBODY_RUNS);
    };
    // What the system says of who is there, never what they say of themselves.
    if !line
        .socket()
        .is_some_and(|socket| commands.is_owners(socket))
    {
        return refuse(line, request, 403, ONLY_OWNER);
    }
    let body = request
        .length(LONGEST_ASKED)
        .and_then(|length| http::body(line, hub.clock(), request, length));
    let body = match body {
        Ok(body) => body,
        Err(refused) => {
            return refused.reply().map_or(Ok(()), |reply| {
                refuse(line, request, reply.status, &reply.body)
            });
        }
    };
    let asked = match Asked::read(&body) {
        Ok(asked) => asked,
        Err(why) => return http::write(line, &Reply::text(400, why)),
    };
    let one = hub.running().take();
    if one.is_none() || hub.bell.is_stopping() {
        return http::write(line, &Reply::text(503, BUSY));
    }
    let look = |query: &str, patience| hub.look_here(query, patience);
    let mut caller = AtTheSocket {
        line,
        has_begun: false,
    };
    // What goes wrong in it is told by whoever asked, which runs it again by itself: here it is
    // a command that did not answer (`crates/pacer/src/reports/hook.rs`).
    let ran = panic::catch_unwind(AssertUnwindSafe(|| {
        commands.run(&asked, &look, &mut caller)
    }));
    let ran = ran.unwrap_or_else(|_| {
        Err(NotHere {
            status: 503,
            why: FELL_OVER.to_owned(),
        })
    });
    let AtTheSocket { line, has_begun } = caller;
    drop(one);
    match ran {
        Ok(ran) => {
            let frames = frames(&ran);
            // More than the small program reads: it runs the command again by itself.
            if BEGINS.len() + frames.len() > LONGEST_SAID {
                return Ok(());
            }
            line.patience(http::PATIENCE)?;
            line.write_all(&frames)?;
            line.flush()?;
            commands.told(&asked, &ran);
            Ok(())
        }
        Err(refusal) if !has_begun => http::write(line, &Reply::text(refusal.status, refusal.why)),
        // It ran, and ends without saying how: whoever asked runs it again by itself.
        Err(_) => Ok(()),
    }
}

/// The small program at the other end of the socket.
struct AtTheSocket<'a> {
    line: &'a mut dyn Line,
    has_begun: bool,
}

impl Caller for AtTheSocket<'_> {
    fn begins(&mut self) -> bool {
        let said = self
            .line
            .patience(http::PATIENCE)
            .and_then(|()| self.line.write_all(BEGINS));
        self.has_begun = said.is_ok();
        self.has_begun
    }

    fn is_gone(&mut self) -> bool {
        self.line.is_gone()
    }
}

/// What a command wrote, and how it ended, as the small program reads it.
pub fn frames(ran: &Ran) -> Vec<u8> {
    let length = ran
        .said
        .iter()
        .map(|(_, said)| said.len() + 16)
        .sum::<usize>();
    let mut all = Vec::with_capacity(length + 16);
    for (stream, said) in &ran.said {
        let name = match stream {
            Stream::Out => "out",
            Stream::Err => "err",
        };
        all.extend_from_slice(format!("{name} {}\n", said.len()).as_bytes());
        all.extend_from_slice(said);
    }
    all.extend_from_slice(format!("exit {}\n", ran.code).as_bytes());
    all
}

impl Hub {
    /// One look for a command that runs here, as `/v1/look` answers one that asks about a
    /// moment: at once. `None` where nobody answers looks, or the store could not be read, or
    /// others are asked for longer than `patience`: the command reads the store itself then, as
    /// the whole program does where the socket does not answer.
    pub(crate) fn look_here(&self, query: &str, patience: Duration) -> Option<String> {
        self.look_within(patience, self.looks()?, &pairs(query))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(records: &[&[u8]]) -> Vec<u8> {
        let mut body = vec![];
        for record in records {
            body.extend_from_slice(record);
            body.push(0);
        }
        body
    }

    #[test]
    fn a_request_says_what_was_asked_and_with_what() {
        let asked = Asked::read(&body(&[
            KIND.as_bytes(),
            b"program 16777232 1234",
            b"pid 42",
            b"parent 41",
            b"folder /work/here",
            b"names HOME PACE_MODEL TZ",
            b"word gate",
            b"word --model",
            b"word opus 5",
            b"set HOME=/home/sam",
            b"set PACE_MODEL=a=b",
            b"what a newer one says",
        ]))
        .unwrap();
        assert_eq!(asked.program, (16_777_232, 1234));
        assert_eq!((asked.pid, asked.parent), (42, Some(41)));
        assert_eq!(asked.folder, "/work/here");
        assert_eq!(asked.names, ["HOME", "PACE_MODEL", "TZ"]);
        assert_eq!(asked.words, ["gate", "--model", "opus 5"]);
        assert_eq!(asked.variable("PACE_MODEL").unwrap(), "a=b");
        assert_eq!(asked.variable("TZ"), None);
    }

    /// As `getenv` and the small program find one: a name that is there twice is what it
    /// says first.
    #[test]
    fn a_variable_that_is_there_twice_is_the_first() {
        let asked = Asked::read(&body(&[
            KIND.as_bytes(),
            b"program 1 2",
            b"pid 3",
            b"set HOME=/home/sam",
            b"set HOME=/elsewhere",
        ]))
        .unwrap();
        assert_eq!(asked.variable("HOME").unwrap(), "/home/sam");
    }

    #[test]
    fn a_request_of_another_kind_or_cut_short_is_none() {
        let whole = [KIND.as_bytes(), b"program 1 2", b"pid 3"];
        assert!(Asked::read(&body(&whole)).is_ok());
        let mut cut = body(&whole);
        cut.pop();
        assert!(Asked::read(&cut).is_err());
        assert!(Asked::read(&body(&[b"pacer-run 2", b"program 1 2", b"pid 3"])).is_err());
        assert!(Asked::read(&body(&[KIND.as_bytes(), b"pid 3"])).is_err());
        assert!(Asked::read(&body(&[KIND.as_bytes(), b"program 1", b"pid 3"])).is_err());
        assert!(Asked::read(b"").is_err());
    }

    #[test]
    fn what_was_written_goes_back_in_its_order_with_its_end() {
        let ran = Ran {
            said: vec![
                (Stream::Err, b"pace: a\n".to_vec()),
                (Stream::Out, b"pace: GO.\n".to_vec()),
            ],
            code: 10,
            took: 3,
        };
        assert_eq!(
            frames(&ran),
            b"err 8\npace: a\nout 10\npace: GO.\nexit 10\n".to_vec()
        );
    }

    #[test]
    fn so_many_run_at_once_and_no_more() {
        let running = Running::default();
        let all: Vec<_> = (0..MOST_RUNNING).map(|_| running.take().unwrap()).collect();
        assert!(running.take().is_none());
        drop(all);
        assert!(running.take().is_some());
    }

    /// A command that writes `said` bytes, or goes wrong before it begins or after, and counts
    /// what it was told.
    #[cfg(unix)]
    struct Writes {
        said: usize,
        falls: Falls,
        told: std::sync::Arc<AtomicUsize>,
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, PartialEq)]
    enum Falls {
        Not,
        Before,
        After,
    }

    #[cfg(unix)]
    impl Commands for Writes {
        fn is_owners(&self, _: &std::os::unix::net::UnixStream) -> bool {
            true
        }

        fn run(&self, _: &Asked, _: &Look<'_>, caller: &mut dyn Caller) -> Result<Ran, NotHere> {
            assert!(self.falls != Falls::Before, "a command that goes wrong");
            caller.begins();
            assert!(self.falls != Falls::After, "a command that goes wrong");
            Ok(Ran {
                said: vec![(Stream::Out, vec![b'x'; self.said])],
                code: 0,
                took: 1,
            })
        }

        fn told(&self, _: &Asked, _: &Ran) {
            self.told.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// What the socket was told of a command that writes `said` bytes, or goes wrong, and
    /// whether it was counted as a run.
    #[cfg(unix)]
    #[allow(clippy::disallowed_methods)] // how long a read waits
    fn told_of(said: usize, falls: Falls) -> (Vec<u8>, usize) {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        use std::sync::Arc;
        use std::time::Duration;

        use pacer_api::About;
        use pacer_domain::{Switcher, UtcMs, WriterId, Zone};
        use pacer_ports::testing::{ManualClock, MemoryStore};

        use crate::hub::Parts;
        use crate::token::TokenFile;

        let hub = Hub::new(Parts {
            store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
            clock: Arc::new(ManualClock::at(UtcMs(1_772_884_800_000))),
            zone: Box::new(|_| Zone::utc()),
            names: crate::testing::names(),
            about: About::new("0", "w1".to_owned(), &[]),
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(|_| {}),
        });
        let told = Arc::new(AtomicUsize::new(0));
        hub.run_with(Box::new(Writes {
            said,
            falls,
            told: Arc::clone(&told),
        }));
        let asked = body(&[KIND.as_bytes(), b"program 1 2", b"pid 3", b"word gate"]);
        let (mut here, mut there) = UnixStream::pair().unwrap();
        let head = format!(
            "POST /v1/run HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            asked.len()
        );
        there.write_all(head.as_bytes()).unwrap();
        there.write_all(&asked).unwrap();
        // The other end reads as it is written to, as the small program does.
        there
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let reading = std::thread::spawn(move || {
            let mut all = vec![];
            there.read_to_end(&mut all).unwrap();
            all
        });
        let mut request = http::read(&mut here, hub.clock()).unwrap();
        answer(&mut here, &hub, &mut request).unwrap();
        drop(here);
        (reading.join().unwrap(), told.load(Ordering::Relaxed))
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_is_sent_and_counted_only_where_the_small_program_reads_it_whole() {
        let (said, told) = told_of(100, Falls::Not);
        assert!(
            said.starts_with(BEGINS),
            "{}",
            String::from_utf8_lossy(&said)
        );
        assert!(
            said.ends_with(b"exit 0\n"),
            "{}",
            String::from_utf8_lossy(&said)
        );
        assert_eq!(told, 1);
        // One that it would not read whole: it runs the command again by itself, and that run
        // is the one that counts.
        let (said, told) = told_of(LONGEST_SAID, Falls::Not);
        assert_eq!(said, BEGINS);
        assert_eq!(told, 0);
    }

    /// Whoever asked tells of what goes wrong in it, as it runs it again by itself: before it
    /// began, it hears why; after, the answer ends without saying how it ended.
    #[cfg(unix)]
    #[test]
    fn a_command_that_goes_wrong_here_is_not_counted_and_is_run_by_whoever_asked() {
        let (said, told) = told_of(100, Falls::Before);
        let said = String::from_utf8_lossy(&said);
        assert!(said.starts_with("HTTP/1.1 503"), "{said}");
        assert!(said.ends_with(FELL_OVER), "{said}");
        assert_eq!(told, 0);
        let (said, told) = told_of(100, Falls::After);
        assert_eq!(said, BEGINS);
        assert_eq!(told, 0);
    }
}
