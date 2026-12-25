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
//! ```
//!
//! The answer is a head that says that it runs, at once, and once it is done what it wrote to
//! each stream in the order it wrote it, and its end: `out LENGTH\n` and as many bytes, `err
//! LENGTH\n` and as many, and last `exit CODE\n`. Anything else is no answer, and the small
//! program runs the whole one.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// So many run at once at the most. One that comes then runs the whole program itself. Each
/// takes a thread that answers, and a gate that reads the store asks this daemon at its
/// socket for a part of that: fewer than the door's places, so that there is one for each.
const MOST_RUNNING: usize = 16;

const ONLY_OWNER: &str = "A command is run here for the user this daemon runs as alone\n";
const NOBODY_RUNS: &str = "This daemon runs no commands\n";
const BUSY: &str = "Too many commands run here now: run this one yourself\n";

/// Who runs a command that is handed on: the program that the daemon is.
pub trait Commands: Send + Sync {
    /// Whether whoever is at the other end of `socket` is the user this daemon runs as, by
    /// what the system says of it.
    fn is_owners(&self, socket: &std::os::unix::net::UnixStream) -> bool;

    /// Runs what `asked` says as the program would run it, if it can be run here as it would
    /// run there. `look` answers a look at the limits as `/v1/look` would, at once. `began`
    /// tells whoever asked that it runs, once, before it does: `false` when nobody is there to
    /// hear it, and then it does not run.
    fn run(
        &self,
        asked: &Asked,
        look: &dyn Fn(&str) -> Option<String>,
        began: &mut dyn FnMut() -> bool,
    ) -> Result<Ran, NotHere>;

    /// What it ran was told to whoever asked, whole. Only then is it a run: where the
    /// connection ends before that, whoever asked runs it again by itself, and that one is the
    /// run that counts.
    fn told(&self, asked: &Asked, ran: &Ran);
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
                b"set" => {
                    let at = said
                        .iter()
                        .position(|byte| *byte == b'=')
                        .ok_or("No value\n")?;
                    let name =
                        std::str::from_utf8(&said[..at]).map_err(|_| "A name that is no text\n")?;
                    let value = OsString::from_vec(said[at + 1..].to_vec());
                    asked.variables.push((name.to_owned(), value));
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

    /// The variable `name` as it was handed on: `None` where it was not set.
    pub fn variable(&self, name: &str) -> Option<&OsString> {
        let found = self.variables.iter().rev().find(|(set, _)| set == name);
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
    let look = |query: &str| hub.look_here(query);
    let mut has_begun = false;
    let ran = {
        let mut began = || {
            line.patience(http::PATIENCE)
                .and_then(|()| line.write_all(BEGINS))
                .is_ok_and(|()| {
                    has_begun = true;
                    true
                })
        };
        commands.run(&asked, &look, &mut began)
    };
    drop(one);
    match ran {
        Ok(ran) => {
            line.patience(http::PATIENCE)?;
            line.write_all(&frames(&ran))?;
            line.flush()?;
            commands.told(&asked, &ran);
            Ok(())
        }
        Err(refusal) if !has_begun => http::write(line, &Reply::text(refusal.status, refusal.why)),
        // It ran, and ends without saying how: whoever asked runs it again by itself.
        Err(_) => Ok(()),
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
    /// moment: at once. `None` where nobody answers looks, or the store could not be read.
    pub(crate) fn look_here(&self, query: &str) -> Option<String> {
        let looks = self.looks()?;
        let reply = self.look(looks, &pairs(query));
        (reply.status == 200).then_some(reply.body)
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
}
