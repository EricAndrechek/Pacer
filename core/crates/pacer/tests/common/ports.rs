//! Asking at a port of this computer, as other programs do.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

/// One that nobody has at this moment.
pub fn free() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

/// The status and the body.
pub fn parts(answer: &str) -> (u16, &str) {
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), body)
}

pub fn request(method: &str, path: &str, headers: &str, body: &str) -> String {
    let length = body.len();
    format!("{method} {path} HTTP/1.1\r\n{headers}Content-Length: {length}\r\n\r\n{body}")
}

/// What is answered at the port, as text.
pub fn ask(port: u16, request: &str) -> String {
    let mut line = TcpStream::connect(("127.0.0.1", port)).unwrap();
    line.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    line.read_to_string(&mut answer).unwrap();
    answer
}

pub fn get(port: u16, path: &str, headers: &str) -> (u16, String) {
    let answer = ask(port, &request("GET", path, headers, ""));
    let (status, body) = parts(&answer);
    (status, body.to_owned())
}

pub fn is_closed(port: u16) -> bool {
    let tried = TcpStream::connect(("127.0.0.1", port));
    tried.is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused)
}
