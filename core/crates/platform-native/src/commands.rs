//! Starts other programs, and does not wait for them for ever.

use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// How a program ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    /// `None` when something killed it.
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

impl Ended {
    pub fn is_good(&self) -> bool {
        self.code == Some(0)
    }
}

/// More than any answer that is asked for here.
const LONGEST: u64 = 1024 * 1024;

/// Runs `program` with `words`, with nothing to read, and `environment` beside what
/// this process has. An error of kind `TimedOut` if it has to be killed after `limit`.
#[allow(clippy::disallowed_methods)] // this crate is where processes start
pub fn run(
    program: &OsStr,
    words: &[&OsStr],
    environment: &[(&str, &OsStr)],
    limit: Duration,
) -> io::Result<Ended> {
    let mut child = Command::new(program)
        .args(words)
        .envs(environment.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Read while it runs: a full pipe would stop it.
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let code = wait(&mut child, limit)?;
    // A program that it started and left behind may hold the pipe open.
    let text = |read: mpsc::Receiver<String>| read.recv_timeout(limit).unwrap_or_default();
    let (out, err) = (text(out), text(err));
    Ok(Ended { code, out, err })
}

#[allow(clippy::disallowed_methods)] // how long it took, not what time it is
fn wait(child: &mut Child, limit: Duration) -> io::Result<Option<i32>> {
    let started = Instant::now();
    loop {
        if let Some(ended) = child.try_wait()? {
            return Ok(ended.code());
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(2));
    }
}

fn reader(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (tell, told) = mpsc::channel();
    let read = move || {
        let mut text = vec![];
        if let Some(from) = from {
            let _ = from.take(LONGEST).read_to_end(&mut text);
        }
        let _ = tell.send(String::from_utf8_lossy(&text).into_owned());
    };
    // Without a thread there is no text, and whoever waits hears that.
    let _ = thread::Builder::new().spawn(read);
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(line: &str, limit: Duration) -> io::Result<Ended> {
        let words = ["-c".as_ref(), line.as_ref()];
        run("/bin/sh".as_ref(), &words, &[("X", "y".as_ref())], limit)
    }

    #[test]
    fn what_it_says_and_how_it_ends() {
        let long = Duration::from_secs(20);
        let ended = shell("echo $X; echo no >&2; exit 3", long).expect("ran");
        assert_eq!((ended.code, ended.is_good()), (Some(3), false));
        assert_eq!((&*ended.out, &*ended.err), ("y\n", "no\n"));
        // More than a pipe holds.
        let much = shell("head -c 200000 /dev/zero | tr '\\0' x", long).expect("ran");
        assert_eq!(much.out.len(), 200_000);
        let gone = run("/nonexistent".as_ref(), &[], &[], long);
        assert_eq!(gone.expect_err("none").kind(), ErrorKind::NotFound);
    }

    #[test]
    fn one_that_hangs_is_ended() {
        let hung = shell("sleep 60", Duration::from_millis(50));
        assert_eq!(hung.expect_err("killed").kind(), ErrorKind::TimedOut);
    }
}
