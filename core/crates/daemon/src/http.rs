//! As much of HTTP/1.1 as is needed here: one request for each connection.
//!
//! Reading the request is `httparse`'s work, which hyper uses too. The small servers
//! there are (tiny_http, rouille) wait without end for a request that comes slowly, and
//! the large ones bring an async runtime for what is a handful of connections.

use std::io::{self, BufWriter, Read, Write};
use std::time::Duration;

use pacer_ports::Clock;
use serde::Serialize;

use crate::routes::{JSON, Reply};

/// Both directions of a connection.
pub trait Line: Read + Write + Send {
    /// How long one read or write may take from now on.
    fn patience(&self, time: Duration) -> io::Result<()>;

    /// Whoever is there may be there, and keeps the place (`hall.rs`).
    fn settle(&mut self) {}

    /// The same connection once more, to be answered on later by another thread: it stays
    /// open when this one is dropped. `None` where it can only be answered now.
    fn keep(&mut self) -> Option<Box<dyn Line>> {
        None
    }

    /// Whoever asked has closed its end, as a command that was ended has: asked without
    /// waiting, of one that was kept and is to be answered later.
    fn is_gone(&mut self) -> bool {
        false
    }

    /// The socket of this computer that it is, if it is one: the system says who is at its
    /// other end.
    #[cfg(unix)]
    fn socket(&self) -> Option<&std::os::unix::net::UnixStream> {
        None
    }
}

impl Line for std::net::TcpStream {
    fn patience(&self, time: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(time))?;
        self.set_write_timeout(Some(time))
    }

    fn keep(&mut self) -> Option<Box<dyn Line>> {
        Some(Box::new(self.try_clone().ok()?))
    }

    fn is_gone(&mut self) -> bool {
        is_closed(self, Self::set_nonblocking)
    }
}

#[cfg(unix)]
impl Line for std::os::unix::net::UnixStream {
    fn patience(&self, time: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(time))?;
        self.set_write_timeout(Some(time))
    }

    fn keep(&mut self) -> Option<Box<dyn Line>> {
        Some(Box::new(self.try_clone().ok()?))
    }

    fn is_gone(&mut self) -> bool {
        is_closed(self, Self::set_nonblocking)
    }

    fn socket(&self) -> Option<&std::os::unix::net::UnixStream> {
        Some(self)
    }
}

/// Whether `line` reads its end at once, or an error that is not that nothing is there yet.
/// It said its whole request, so whoever is there sends nothing more: a byte that comes all
/// the same says only that it is there. `at_once` makes reading not wait, or wait again.
fn is_closed<L: Read>(line: &mut L, at_once: impl Fn(&L, bool) -> io::Result<()>) -> bool {
    if at_once(line, true).is_err() {
        return false;
    }
    let mut byte = [0; 1];
    let is_closed = match line.read(&mut byte) {
        Ok(read) => read == 0,
        Err(error) => !matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
        ),
    };
    // Where this fails the answer is not written, and who waits looks for itself.
    let _ = at_once(line, false);
    is_closed
}

/// A whole request, or one piece of an answer.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// What a port gives a connection to say its request in. Any program of this computer can
/// come to one, and one that says nothing has a place that others need.
pub const PORT_PATIENCE: Duration = Duration::from_secs(2);

/// As the app has it. A browser sends all its cookies for `localhost`.
const LONGEST: usize = 64 * 1024;
const MOST_HEADERS: usize = 100;

/// Where agents show the token for telemetry. Not `Authorization`: Claude Code sends the same
/// headers to everybody it is to tell something, and a person's own collector may want theirs
/// in that one.
pub const TOKEN: &str = "x-pacer-token";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path, with the question after it.
    pub target: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub authorization: Option<String>,
    /// [`TOKEN`].
    pub token: Option<String>,
    pub content_type: Option<String>,
    pub content_encoding: Option<String>,
    pub content_length: Option<String>,
    /// What of the body came together with the headers.
    pub begun: Vec<u8>,
}

/// Why there is no request.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Wrong,
    TooLong,
    /// Nothing says how much comes after the headers.
    NoLength,
    TooLarge,
    TooSlow,
    /// Nobody is there any more to be told anything.
    Gone,
}

impl Refused {
    pub fn reply(&self) -> Option<Reply> {
        Some(match self {
            Self::Wrong => Reply::text(400, "Bad Request\n"),
            Self::TooLong => Reply::text(431, "Request Header Fields Too Large\n"),
            Self::NoLength => Reply::text(411, "Length Required\n"),
            Self::TooLarge => Reply::text(413, "Content Too Large\n"),
            Self::TooSlow => Reply::text(408, "Request Timeout\n"),
            Self::Gone => return None,
        })
    }
}

/// The time by which all of something has to be there, however many pieces it comes in.
struct Deadline<'a> {
    clock: &'a dyn Clock,
    end: i64,
    patience: i64,
}

impl<'a> Deadline<'a> {
    fn after(patience: Duration, clock: &'a dyn Clock) -> Self {
        let patience = i64::try_from(patience.as_millis()).unwrap_or(i64::MAX);
        Self {
            clock,
            end: clock.now().0.saturating_add(patience),
            patience,
        }
    }

    /// The next piece. Empty when there is no more.
    fn read<'b>(&self, line: &mut dyn Line, piece: &'b mut [u8]) -> Result<&'b [u8], Refused> {
        loop {
            // No longer than the patience, also when the clock is set back meanwhile.
            let left = (self.end - self.clock.now().0).min(self.patience);
            let Some(left) = u64::try_from(left).ok().filter(|left| *left > 0) else {
                return Err(Refused::TooSlow);
            };
            line.patience(Duration::from_millis(left))
                .map_err(|_| Refused::Gone)?;
            match line.read(piece) {
                Ok(length) => return Ok(&piece[..length]),
                Err(error) => match error.kind() {
                    io::ErrorKind::Interrupted => {}
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                        return Err(Refused::TooSlow);
                    }
                    _ => return Err(Refused::Gone),
                },
            }
        }
    }
}

/// [`read_within`] what a port gives.
pub fn read(line: &mut dyn Line, clock: &dyn Clock) -> Result<Request, Refused> {
    read_within(line, clock, PORT_PATIENCE)
}

/// Reads up to the end of the headers. What comes after is for [`body`].
pub fn read_within(
    line: &mut dyn Line,
    clock: &dyn Clock,
    wait: Duration,
) -> Result<Request, Refused> {
    let deadline = Deadline::after(wait, clock);
    let mut head = Vec::new();
    let mut piece = [0; 4096];
    loop {
        match deadline.read(line, &mut piece)? {
            [] if head.is_empty() => return Err(Refused::Gone),
            [] => return Err(Refused::Wrong),
            piece => head.extend_from_slice(piece),
        }
        if let Some(request) = parse(&head)? {
            return Ok(request);
        }
        if head.len() > LONGEST {
            return Err(Refused::TooLong);
        }
    }
}

impl Request {
    /// How many bytes come after the headers, if that is said and no more than `most`.
    pub fn length(&self, most: usize) -> Result<usize, Refused> {
        let length = self.content_length.as_deref().ok_or(Refused::NoLength)?;
        let is_number = length.bytes().all(|byte| byte.is_ascii_digit());
        // Too many digits for a number is too large, too.
        match length.parse() {
            _ if !is_number || length.is_empty() => Err(Refused::Wrong),
            Ok(length) if length <= most => Ok(length),
            _ => Err(Refused::TooLarge),
        }
    }
}

/// The body of `request`, which then has none any more. `length` is what it says itself.
/// It is read only of somebody who may send it, so who does has a place from now on.
///
/// Room is made as it comes: that a length is said costs nothing yet.
pub fn body(
    line: &mut dyn Line,
    clock: &dyn Clock,
    request: &mut Request,
    length: usize,
) -> Result<Vec<u8>, Refused> {
    line.settle();
    let deadline = Deadline::after(PATIENCE, clock);
    let mut body = std::mem::take(&mut request.begun);
    request.content_length = None;
    let mut piece = [0; 16 * 1024];
    while body.len() < length {
        match deadline.read(line, &mut piece)? {
            [] => return Err(Refused::Gone),
            piece => body.extend_from_slice(piece),
        }
    }
    body.truncate(length);
    Ok(body)
}

/// Lets somebody finish who was told no and is still sending, for a second. If the connection
/// was closed with as much as one byte of theirs unread, the system would break it off: they
/// could see that and not the answer, and come again. So however much it is, all of it is
/// read, and kept nowhere.
pub fn hear_out(line: &mut dyn Line, clock: &dyn Clock, request: &Request) {
    let length = match request.length(usize::MAX) {
        Ok(length) => length,
        Err(Refused::TooLarge) => usize::MAX,
        Err(_) => return,
    };
    let deadline = Deadline::after(Duration::from_secs(1), clock);
    let mut piece = [0; 16 * 1024];
    let mut heard = request.begun.len();
    while heard < length {
        match deadline.read(line, &mut piece) {
            Ok([]) | Err(_) => return,
            Ok(piece) => heard += piece.len(),
        }
    }
}

/// `None` when the end is not there yet.
fn parse(head: &[u8]) -> Result<Option<Request>, Refused> {
    let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    let end = match request.parse(head) {
        Ok(httparse::Status::Complete(end)) => end,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(httparse::Error::TooManyHeaders) => return Err(Refused::TooLong),
        Err(_) => return Err(Refused::Wrong),
    };
    let (Some(method), Some(target)) = (request.method, request.path) else {
        return Err(Refused::Wrong);
    };
    let mut read = Request {
        method: method.to_owned(),
        target: target.to_owned(),
        begun: head[end..].to_vec(),
        ..Request::default()
    };
    for header in request.headers.iter() {
        let slot = match header.name.to_ascii_lowercase().as_str() {
            "host" => &mut read.host,
            "origin" => &mut read.origin,
            "authorization" => &mut read.authorization,
            TOKEN => &mut read.token,
            "content-type" => &mut read.content_type,
            "content-encoding" => &mut read.content_encoding,
            "content-length" => &mut read.content_length,
            _ => continue,
        };
        // Two of one of these are somebody's trick.
        if slot.is_some() {
            return Err(Refused::Wrong);
        }
        let value = String::from_utf8_lossy(header.value);
        *slot = Some(value.trim().to_owned());
    }
    Ok(Some(read))
}

pub fn write(line: &mut dyn Line, reply: &Reply) -> io::Result<()> {
    let Reply {
        status,
        kind,
        headers,
        body,
    } = reply;
    let mut answer = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n",
        reason(*status),
        body.len()
    );
    for (name, value) in *headers {
        answer.push_str(&format!("{name}: {value}\r\n"));
    }
    answer.push_str("Connection: close\r\n\r\n");
    answer.push_str(body);
    line.patience(PATIENCE)?;
    line.write_all(answer.as_bytes())
}

/// An answer whose length nobody knows before its end. That is where the connection ends.
pub fn write_long(line: &mut dyn Line, answer: &impl Serialize) -> io::Result<()> {
    line.patience(PATIENCE)?;
    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: {JSON}\r\nConnection: close\r\n\r\n");
    line.write_all(head.as_bytes())?;
    let mut out = BufWriter::with_capacity(64 * 1024, line);
    pacer_api::write(answer, &mut out)?;
    out.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        _ => "Service Unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_once_all_of_it_is_there() {
        let whole = b"GET /v1/session?id=s1 HTTP/1.1\r\nHOST:  localhost:7223 \r\nx: y\r\n\r\nrest";
        for end in 0..whole.len() - 6 {
            assert_eq!(parse(&whole[..end]), Ok(None), "{end}");
        }
        let request = parse(whole).unwrap().unwrap();
        assert_eq!(request.method, "GET");
        assert_eq!(request.target, "/v1/session?id=s1");
        assert_eq!(request.host.as_deref(), Some("localhost:7223"));
        assert_eq!(request.origin, None);
        assert_eq!(request.begun, b"rest");
    }

    #[test]
    fn a_length_is_a_number_and_not_too_large() {
        let length = |said: Option<&str>| {
            let request = Request {
                content_length: said.map(str::to_owned),
                ..Request::default()
            };
            request.length(1000)
        };
        assert_eq!(length(Some("1000")), Ok(1000));
        assert_eq!(length(Some("0")), Ok(0));
        assert_eq!(length(None), Err(Refused::NoLength));
        for too_large in ["1001", "99999999999999999999999999"] {
            assert_eq!(length(Some(too_large)), Err(Refused::TooLarge));
        }
        for wrong in ["", "-1", "+1", "1, 1", "0x10"] {
            assert_eq!(length(Some(wrong)), Err(Refused::Wrong), "{wrong}");
        }
    }

    #[test]
    fn what_is_no_request_is_refused() {
        let refused = |head: &str| parse(head.as_bytes()).unwrap_err();
        assert_eq!(refused("\x16\x03\x01 tls\r\n\r\n"), Refused::Wrong);
        assert_eq!(refused("GET / HTTP/2.0\r\n\r\n"), Refused::Wrong);
        assert_eq!(refused("GET / HTTP/1.1\r\na b: c\r\n\r\n"), Refused::Wrong);
        let two = "GET / HTTP/1.1\r\nHost: localhost\r\nhost: evil.example\r\n\r\n";
        assert_eq!(refused(two), Refused::Wrong);
        let many = format!("GET / HTTP/1.1\r\n{}\r\n", "a: b\r\n".repeat(101));
        assert_eq!(refused(&many), Refused::TooLong);
    }

    /// One that waits to be answered is asked whether whoever asked is still there, and is
    /// answered as before when it is.
    #[cfg(unix)]
    #[test]
    #[allow(clippy::disallowed_methods)] // how long a read waits
    fn a_connection_whose_other_end_was_closed_is_gone() {
        use std::os::unix::net::UnixStream;
        let (mut here, mut there) = UnixStream::pair().unwrap();
        let mut kept = here.keep().unwrap();
        assert!(!kept.is_gone());
        there.write_all(b"x").unwrap();
        assert!(!kept.is_gone(), "it said something");
        kept.write_all(b"answer").unwrap();
        let mut answer = [0; 6];
        there.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"answer");
        // Reading waits again, until its time is up.
        here.set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let began = std::time::Instant::now();
        assert!(here.read(&mut [0; 1]).is_err());
        assert!(
            began.elapsed() >= Duration::from_millis(250),
            "it did not wait"
        );
        drop(there);
        assert!(kept.is_gone());
    }
}
