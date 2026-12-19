//! Asks the daemon, and is never kept waiting by it: one that is not there, hangs or is
//! of another version is no different from none.
//!
//! What a command gains is the look at every transcript. The answers it then reads from
//! the store itself, like the daemon would.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use pacer_api::{About, FRESH, SOCKET};

/// The daemon answers this from memory, at most after a tenth of a second for what is just
/// coming in. When it does not, finding out for oneself is the shorter way.
const PATIENCE: Duration = Duration::from_millis(200);

const LONGEST: u64 = 1024 * 1024;

/// The daemon that keeps the store in `folder`, when it is of this `version`, so that
/// it reads the same things in the same way. What the system has told it of is in the store
/// then, or the daemon does not say that it is. Of what was written within the last second it
/// may not have heard.
pub fn daemon(folder: &Path, version: &str, store: &str) -> Option<About> {
    let about = about(folder, format!("/?{FRESH}"));
    about.filter(|about| about.version == version && about.store == store)
}

/// The daemon that runs for `folder`, of whatever version it is.
pub fn any_daemon(folder: &Path) -> Option<About> {
    about(folder, "/".to_owned())
}

fn about(folder: &Path, path: String) -> Option<About> {
    let answer = get(&folder.join(SOCKET), path, PATIENCE)?;
    serde_json::from_str(&answer).ok()
}

/// The answer at `path`, if there is one in that time.
fn get(socket: &Path, path: String, patience: Duration) -> Option<String> {
    let (tell, told) = mpsc::channel();
    let socket = PathBuf::from(socket);
    // On a thread that may be left behind. A time limit on the socket is not enough: to
    // connect to a daemon that hangs waits without end, once enough others have tried.
    let asking = thread::Builder::new().spawn(move || {
        let answer = ask(&socket, &path);
        // Nobody may be waiting any more.
        let _ = tell.send(answer);
    });
    asking.ok()?;
    let answer = told.recv_timeout(patience).ok()?.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.1 200 ").then(|| body.to_owned())
}

#[cfg(unix)]
fn ask(socket: &Path, path: &str) -> io::Result<String> {
    let mut line = std::os::unix::net::UnixStream::connect(socket)?;
    line.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())?;
    let mut answer = String::new();
    line.take(LONGEST).read_to_string(&mut answer)?;
    Ok(answer)
}

#[cfg(not(unix))]
fn ask(_: &Path, _: &str) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}
