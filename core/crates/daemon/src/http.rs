//! As much of HTTP/1.1 as the local API needs: one GET for each connection.
//!
//! Reading the request is `httparse`'s work, which hyper uses too. The small servers
//! there are (tiny_http, rouille) wait without end for a request that comes slowly, and
//! the large ones bring an async runtime for what is a handful of connections.

use std::io::{self, Read, Write};
use std::time::Duration;

use pacer_ports::Clock;

use crate::routes::Reply;

/// Both directions of a connection.
pub trait Line: Read + Write + Send {
    /// How long one read or write may take from now on.
    fn patience(&self, time: Duration) -> io::Result<()>;
}

impl Line for std::net::TcpStream {
    fn patience(&self, time: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(time))?;
        self.set_write_timeout(Some(time))
    }
}

#[cfg(unix)]
impl Line for std::os::unix::net::UnixStream {
    fn patience(&self, time: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(time))?;
        self.set_write_timeout(Some(time))
    }
}

/// A whole request, or one piece of an answer.
pub const PATIENCE: Duration = Duration::from_secs(5);

/// As the app has it. A browser sends all its cookies for `localhost`.
const LONGEST: usize = 64 * 1024;
const MOST_HEADERS: usize = 100;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path, with the question after it.
    pub target: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub authorization: Option<String>,
}

/// Why there is no request.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Wrong,
    TooLong,
    TooSlow,
    /// Nobody is there any more to be told anything.
    Gone,
}

impl Refused {
    pub fn reply(&self) -> Option<Reply> {
        Some(match self {
            Self::Wrong => Reply::text(400, "Bad Request\n"),
            Self::TooLong => Reply::text(431, "Request Header Fields Too Large\n"),
            Self::TooSlow => Reply::text(408, "Request Timeout\n"),
            Self::Gone => return None,
        })
    }
}

/// Reads up to the end of the headers. What comes after is not looked at.
pub fn read(line: &mut dyn Line, clock: &dyn Clock) -> Result<Request, Refused> {
    let patience = i64::try_from(PATIENCE.as_millis()).unwrap_or(i64::MAX);
    let end = clock.now().0 + patience;
    let mut head = Vec::new();
    let mut piece = [0; 4096];
    loop {
        // No longer than the patience, also when the clock is set back meanwhile.
        let left = (end - clock.now().0).min(patience);
        let Some(left) = u64::try_from(left).ok().filter(|left| *left > 0) else {
            return Err(Refused::TooSlow);
        };
        line.patience(Duration::from_millis(left))
            .map_err(|_| Refused::Gone)?;
        match line.read(&mut piece) {
            Ok(0) if head.is_empty() => return Err(Refused::Gone),
            Ok(0) => return Err(Refused::Wrong),
            Ok(length) => head.extend_from_slice(&piece[..length]),
            Err(error) => match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                    return Err(Refused::TooSlow);
                }
                _ => return Err(Refused::Gone),
            },
        }
        if let Some(request) = parse(&head)? {
            return Ok(request);
        }
        if head.len() > LONGEST {
            return Err(Refused::TooLong);
        }
    }
}

/// `None` when the end is not there yet.
fn parse(head: &[u8]) -> Result<Option<Request>, Refused> {
    let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(head) {
        Ok(httparse::Status::Complete(_)) => {}
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(httparse::Error::TooManyHeaders) => return Err(Refused::TooLong),
        Err(_) => return Err(Refused::Wrong),
    }
    let (Some(method), Some(target)) = (request.method, request.path) else {
        return Err(Refused::Wrong);
    };
    let mut read = Request {
        method: method.to_owned(),
        target: target.to_owned(),
        ..Request::default()
    };
    for header in request.headers.iter() {
        let slot = match header.name.to_ascii_lowercase().as_str() {
            "host" => &mut read.host,
            "origin" => &mut read.origin,
            "authorization" => &mut read.authorization,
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

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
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
}
