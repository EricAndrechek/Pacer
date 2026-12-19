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

use pacer_api::{About, FRESH, SOCKET, setting_path};

/// The daemon answers this from memory, at most after a tenth of a second for what is just
/// coming in. When it does not, finding out for oneself is the shorter way.
const PATIENCE: Duration = Duration::from_millis(200);

/// For somebody who looks how things stand, or sets something: a daemon that is only busy must
/// not be said to be none. Where none runs the system says so at once.
const PATIENCE_TO_LOOK: Duration = Duration::from_secs(2);

/// Longer than the daemon waits for another command that is writing.
const PATIENCE_TO_CHANGE: Duration = Duration::from_secs(60);

const LONGEST: u64 = 1024 * 1024;

/// The daemon that keeps the store in `folder`, when it is of this `version`, so that
/// it reads the same things in the same way. What the system has told it of is in the store
/// then, or the daemon does not say that it is. Of what was written within the last second it
/// may not have heard.
pub fn daemon(folder: &Path, version: &str, store: &str) -> Option<About> {
    let about = about(folder, format!("/?{FRESH}"), PATIENCE);
    about.filter(|about| about.version == version && about.store == store)
}

/// The daemon that runs for `folder`, of whatever version it is. Not for what has to be quick.
pub fn any_daemon(folder: &Path) -> Option<About> {
    about(folder, "/".to_owned(), PATIENCE_TO_LOOK)
}

/// Has the daemon write down a setting, or take back with `None` what was said of it, so that
/// whoever shows it hears of that at once. The status and the text of its answer. Without one
/// nobody knows whether it was done.
pub fn change(
    folder: &Path,
    name: &str,
    about: &[String],
    value: Option<&str>,
) -> Option<(u16, String)> {
    let path = setting_path(name, about);
    let asked = match value {
        Some(value) => request("PUT", &path, value),
        None => request("DELETE", &path, ""),
    };
    exchange(&folder.join(SOCKET), asked, PATIENCE_TO_CHANGE)
}

fn about(folder: &Path, path: String, patience: Duration) -> Option<About> {
    let asked = request("GET", &path, "");
    let (status, answer) = exchange(&folder.join(SOCKET), asked, patience)?;
    let about = serde_json::from_str(&answer).ok();
    about.filter(|_| status == 200)
}

fn request(method: &str, path: &str, body: &str) -> String {
    let length = match method {
        "GET" => String::new(),
        _ => format!("Content-Length: {}\r\n", body.len()),
    };
    format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{length}\r\n{body}")
}

/// The status and the body of the answer, if there is one in that time.
fn exchange(socket: &Path, request: String, patience: Duration) -> Option<(u16, String)> {
    let (tell, told) = mpsc::channel();
    let socket = PathBuf::from(socket);
    // On a thread that may be left behind. A time limit on the socket is not enough: to
    // connect to a daemon that hangs waits without end, once enough others have tried.
    let asking = thread::Builder::new().spawn(move || {
        let answer = ask(&socket, &request);
        // Nobody may be waiting any more.
        let _ = tell.send(answer);
    });
    asking.ok()?;
    let answer = told.recv_timeout(patience).ok()?.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.strip_prefix("HTTP/1.1 ")?.get(..3)?.parse().ok()?;
    Some((status, body.to_owned()))
}

#[cfg(unix)]
fn ask(socket: &Path, request: &str) -> io::Result<String> {
    let mut line = std::os::unix::net::UnixStream::connect(socket)?;
    line.write_all(request.as_bytes())?;
    let mut answer = String::new();
    line.take(LONGEST).read_to_string(&mut answer)?;
    Ok(answer)
}

#[cfg(not(unix))]
fn ask(_: &Path, _: &str) -> io::Result<String> {
    Err(io::ErrorKind::Unsupported.into())
}
