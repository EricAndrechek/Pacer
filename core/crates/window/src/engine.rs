// SPDX-License-Identifier: MIT
//! Asking the daemon: HTTP/1.1, one request for each connection, at its socket on Linux and at
//! its port on 127.0.0.1 where there is no socket (Windows). Never kept waiting: a daemon that
//! does not answer within its time is one that is not answering.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::answers::{self, Changes};
use crate::clock;

/// The longest answer read; a week of readings at full detail is about 3 MB.
const LONGEST: u64 = 64 * 1024 * 1024;

/// How long an answer may take. The daemon answers from memory.
const PATIENCE: Duration = Duration::from_secs(10);

/// Longer than the daemon waits for another command that is writing a setting.
const PATIENCE_TO_CHANGE: Duration = Duration::from_secs(60);

/// Where the daemon is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Door {
    #[cfg(unix)]
    Socket(PathBuf),
    /// `127.0.0.1:7223`, and the token if there is one.
    Port {
        address: String,
        token: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine {
    pub door: Door,
    /// Pacer's data folder, where the socket and the token are.
    pub data: PathBuf,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing at the door.
    NotRunning,
    /// It did not answer in time, or broke off.
    NotAnswering,
    /// It answered with this status and text.
    Said(u16, String),
}

impl Engine {
    /// As the daemon finds its data folder (`pacer-platform-native`'s `Locations`), and the
    /// door: `PACER_SOCKET` or `PACER_API` where they are set, else the socket on Linux and the
    /// usual port elsewhere.
    pub fn find() -> Engine {
        let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let absolute = |path: PathBuf| path.is_absolute().then_some(path);
        let home = std::env::home_dir().unwrap_or_default();
        let data = variable("PACER_DATA_DIR")
            .map(PathBuf::from)
            .and_then(absolute)
            .or_else(|| {
                let xdg = variable("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .and_then(absolute);
                xdg.map(|xdg| xdg.join("pacer"))
            })
            .unwrap_or_else(|| home.join(".local/share/pacer"));
        let port = |address: String| Door::Port {
            address,
            token: read_token(&data),
        };
        let door = match (variable("PACER_API"), variable("PACER_SOCKET")) {
            (Some(address), _) => port(plain_address(&address.to_string_lossy())),
            #[cfg(unix)]
            (None, Some(socket)) => Door::Socket(PathBuf::from(socket)),
            #[cfg(unix)]
            (None, None) => Door::Socket(data.join(pacer_api::SOCKET)),
            #[cfg(not(unix))]
            (None, _) => port("127.0.0.1:7223".to_owned()),
        };
        Engine { door, data }
    }

    /// The text of a 200, or why there is none.
    pub fn get(&self, path: &str) -> Result<String, Trouble> {
        self.ask("GET", path, "", PATIENCE)
    }

    /// Has the daemon store a setting: `Ok` once it is.
    pub fn put(&self, path: &str, body: &str) -> Result<String, Trouble> {
        self.ask("PUT", path, body, PATIENCE_TO_CHANGE)
    }

    fn ask(
        &self,
        method: &str,
        path: &str,
        body: &str,
        patience: Duration,
    ) -> Result<String, Trouble> {
        let mut line = self.connect(patience)?;
        line.write_all(self.request(method, path, body).as_bytes())
            .map_err(|_| Trouble::NotAnswering)?;
        let mut answer = Vec::new();
        line.take(LONGEST)
            .read_to_end(&mut answer)
            .map_err(|_| Trouble::NotAnswering)?;
        let (status, body) = split(&answer).ok_or(Trouble::NotAnswering)?;
        match status {
            200 => Ok(body),
            status => Err(Trouble::Said(status, body.trim().to_owned())),
        }
    }

    /// `/v1/changes`, for as long as the daemon keeps it open.
    pub fn changes(&self, since: Option<u64>) -> Result<Changing, Trouble> {
        let path = match since {
            Some(revision) => format!("/v1/changes?since={revision}"),
            None => "/v1/changes".to_owned(),
        };
        let mut line = self.connect(PATIENCE)?;
        line.write_all(self.request("GET", &path, "").as_bytes())
            .map_err(|_| Trouble::NotAnswering)?;
        let mut reader = BufReader::new(line);
        let mut head = Vec::new();
        // The status and headers, to the blank line.
        loop {
            let mut header = Vec::new();
            reader
                .read_until(b'\n', &mut header)
                .map_err(|_| Trouble::NotAnswering)?;
            if header.is_empty() {
                return Err(Trouble::NotAnswering);
            }
            let blank = header == b"\r\n" || header == b"\n";
            head.extend(header);
            if blank {
                break;
            }
        }
        match split(&head) {
            Some((200, _)) => Ok(Changing {
                reader,
                pending: Vec::new(),
                data: None,
            }),
            Some((status, text)) => Err(Trouble::Said(status, text)),
            None => Err(Trouble::NotAnswering),
        }
    }

    fn request(&self, method: &str, path: &str, body: &str) -> String {
        // Read again at each request: a token made, or replaced, after the window began (the
        // daemon's port is turned on while it runs) is the one that works, where a refused
        // (401, 403) one read at the start never would.
        let token = match &self.door {
            Door::Port { token, .. } => read_token(&self.data).or_else(|| token.clone()),
            #[cfg(unix)]
            Door::Socket(_) => None,
        };
        let token = token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default();
        let length = match method {
            "GET" => String::new(),
            _ => format!("Content-Length: {}\r\n", body.len()),
        };
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{token}{length}\r\n{body}")
    }

    fn connect(&self, patience: Duration) -> Result<Line, Trouble> {
        let gone = |error: io::Error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Trouble::NotRunning,
            _ => Trouble::NotAnswering,
        };
        let line = match &self.door {
            #[cfg(unix)]
            Door::Socket(socket) => Line::Unix(UnixStream::connect(socket).map_err(gone)?),
            Door::Port { address, .. } => {
                // `localhost:7223` is a name, not a `SocketAddr`: resolve it and take the first
                // address that answers.
                let addresses = address.to_socket_addrs().map_err(|_| Trouble::NotRunning)?;
                let mut last = None;
                let mut found = None;
                for address in addresses {
                    match TcpStream::connect_timeout(&address, Duration::from_secs(2)) {
                        Ok(stream) => {
                            found = Some(stream);
                            break;
                        }
                        Err(error) => last = Some(error),
                    }
                }
                match (found, last) {
                    (Some(stream), _) => Line::Tcp(stream),
                    (None, Some(error)) => return Err(gone(error)),
                    (None, None) => return Err(Trouble::NotRunning),
                }
            }
        };
        line.set_timeouts(Some(patience))
            .map_err(|_| Trouble::NotAnswering)?;
        Ok(line)
    }

    /// What a person reads of where it looked.
    pub fn place(&self) -> String {
        match &self.door {
            #[cfg(unix)]
            Door::Socket(socket) => socket.display().to_string(),
            Door::Port { address, .. } => format!("http://{address}"),
        }
    }
}

fn read_token(data: &std::path::Path) -> Option<String> {
    let token = std::fs::read_to_string(data.join("api-token")).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// `http://127.0.0.1:7223/` is `127.0.0.1:7223`.
fn plain_address(text: &str) -> String {
    let text = text.trim();
    let text = text.strip_prefix("http://").unwrap_or(text);
    text.trim_end_matches('/').to_owned()
}

/// The status and the body of an answer: by its length where it has one, else all of it.
fn split(answer: &[u8]) -> Option<(u16, String)> {
    let text = String::from_utf8_lossy(answer);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.lines();
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let length = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    let body = match length {
        Some(length) if body.len() >= length => &body[..length],
        // Shorter than it said: it broke off, and what came is no answer.
        Some(_) => return None,
        None => body,
    };
    Some((status, body.to_owned()))
}

/// A connection to the socket or to the port.
enum Line {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Line {
    /// The same connection once more, for [`Hangup`].
    fn again(&self) -> io::Result<Line> {
        Ok(match self {
            #[cfg(unix)]
            Line::Unix(line) => Line::Unix(line.try_clone()?),
            Line::Tcp(line) => Line::Tcp(line.try_clone()?),
        })
    }

    fn hang_up(&self) {
        let both = std::net::Shutdown::Both;
        let _ = match self {
            #[cfg(unix)]
            Line::Unix(line) => line.shutdown(both),
            Line::Tcp(line) => line.shutdown(both),
        };
    }

    fn set_timeouts(&self, time: Option<Duration>) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Line::Unix(line) => {
                line.set_read_timeout(time)?;
                line.set_write_timeout(time)
            }
            Line::Tcp(line) => {
                line.set_read_timeout(time)?;
                line.set_write_timeout(time)
            }
        }
    }
}

impl Read for Line {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Line::Unix(line) => line.read(buffer),
            Line::Tcp(line) => line.read(buffer),
        }
    }
}

impl Write for Line {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            #[cfg(unix)]
            Line::Unix(line) => line.write(buffer),
            Line::Tcp(line) => line.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            #[cfg(unix)]
            Line::Unix(line) => line.flush(),
            Line::Tcp(line) => line.flush(),
        }
    }
}

/// `/v1/changes` while it is open.
pub struct Changing {
    reader: BufReader<Line>,
    /// What came of a line that is not whole yet.
    pending: Vec<u8>,
    /// The `data:` of the event being read.
    data: Option<String>,
}

/// Ends a `/v1/changes` that another thread waits on, from this one: its [`Changing::next`]
/// returns [`Next::Gone`] at once. The only way to wake a thread that is reading, without
/// having it wake by itself every so often to look.
pub struct Hangup(Line);

impl Hangup {
    pub fn now(&self) {
        self.0.hang_up();
    }
}

/// What came on `/v1/changes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    Changed(Changes),
    /// Nothing within the time asked for.
    Quiet,
    /// The daemon closed it, or went away.
    Gone,
}

impl Changing {
    /// For another thread, to end the wait of this one. `None` where the system gives no
    /// second handle on the connection.
    pub fn hangup(&self) -> Option<Hangup> {
        self.reader.get_ref().again().ok().map(Hangup)
    }

    /// The next event, waiting at most `wait` in all: a deadline made on entry, so keepalive
    /// lines and comments, which each end a read, do not start the waiting over.
    pub fn next(&mut self, wait: Duration) -> Next {
        let wait = wait.max(Duration::from_millis(50));
        let deadline = clock::instant() + wait;
        loop {
            let left = deadline.saturating_duration_since(clock::instant());
            if left.is_zero() {
                return Next::Quiet;
            }
            if self
                .reader
                .get_ref()
                .set_timeouts(Some(left.max(Duration::from_millis(1))))
                .is_err()
            {
                return Next::Gone;
            }
            match self.reader.read_until(b'\n', &mut self.pending) {
                Ok(0) => return Next::Gone,
                Ok(_) if !self.pending.ends_with(b"\n") => return Next::Gone,
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Next::Quiet;
                }
                Err(_) => return Next::Gone,
            }
            let line = std::mem::take(&mut self.pending);
            if let Some(event) = self.line(&String::from_utf8_lossy(&line)) {
                return Next::Changed(event);
            }
        }
    }

    /// One line of server-sent events; an event when it ends one.
    fn line(&mut self, line: &str) -> Option<Changes> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            return self.data.take().and_then(|data| answers::read(&data));
        }
        if let Some(data) = line.strip_prefix("data:") {
            let data = data.strip_prefix(' ').unwrap_or(data);
            match &mut self.data {
                Some(more) => {
                    more.push('\n');
                    more.push_str(data);
                }
                None => self.data = Some(data.to_owned()),
            }
        }
        None
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, clippy::expect_used)] // tests wait and may panic
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_by_its_length_or_to_its_end() {
        let said =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(split(said), Some((200, "{}".to_owned())));
        let long = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"a\":1}";
        assert_eq!(split(long), Some((200, "{\"a\":1}".to_owned())));
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}";
        assert_eq!(split(short), None);
        let refused = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 3\r\n\r\nno\n";
        assert_eq!(split(refused), Some((403, "no\n".to_owned())));
    }

    #[cfg(unix)]
    #[test]
    fn keepalives_do_not_start_the_waiting_over() {
        let (mine, mut theirs) = UnixStream::pair().expect("pair");
        let mut changing = Changing {
            reader: BufReader::new(Line::Unix(mine)),
            pending: Vec::new(),
            data: None,
        };
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopping = stop.clone();
        let keeper = std::thread::spawn(move || {
            while !stopping.load(std::sync::atomic::Ordering::Relaxed) {
                if theirs.write_all(b": keepalive\n\n").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let began = clock::instant();
        let next = changing.next(Duration::from_millis(300));
        let took = began.elapsed();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = keeper.join();
        assert_eq!(next, Next::Quiet);
        assert!(took < Duration::from_secs(2), "took {took:?}");
    }

    #[test]
    fn an_address_may_be_written_as_a_url() {
        assert_eq!(plain_address("http://127.0.0.1:7223/"), "127.0.0.1:7223");
        assert_eq!(plain_address("127.0.0.1:9000"), "127.0.0.1:9000");
    }

    #[test]
    fn a_port_is_asked_with_its_token() {
        let engine = Engine {
            door: Door::Port {
                address: "127.0.0.1:7223".to_owned(),
                token: Some("secret".to_owned()),
            },
            data: PathBuf::new(),
        };
        let asked = engine.request("PUT", "/v1/settings/alerts.on", "true");
        assert!(asked.starts_with("PUT /v1/settings/alerts.on HTTP/1.1\r\n"));
        assert!(asked.contains("Authorization: Bearer secret\r\n"));
        assert!(asked.ends_with("Content-Length: 4\r\n\r\ntrue"));
    }

    #[test]
    fn a_name_for_the_port_is_resolved() {
        let engine = Engine {
            door: Door::Port {
                address: "localhost:1".to_owned(),
                token: None,
            },
            data: PathBuf::new(),
        };
        assert_eq!(engine.get("/"), Err(Trouble::NotRunning));
    }

    #[test]
    fn the_token_is_read_again_for_each_request() {
        let folder =
            std::env::temp_dir().join(format!("pacer-window-token-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let engine = Engine {
            door: Door::Port {
                address: "127.0.0.1:1".to_owned(),
                token: Some("old".to_owned()),
            },
            data: folder.clone(),
        };
        assert!(engine.request("GET", "/", "").contains("Bearer old"));
        std::fs::write(folder.join("api-token"), "new\n").expect("token");
        assert!(engine.request("GET", "/", "").contains("Bearer new"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn nobody_at_a_port_is_not_running() {
        // A port that nothing listens on: the system says so at once.
        let engine = Engine {
            door: Door::Port {
                address: "127.0.0.1:1".to_owned(),
                token: None,
            },
            data: PathBuf::new(),
        };
        assert_eq!(engine.get("/"), Err(Trouble::NotRunning));
    }
}
