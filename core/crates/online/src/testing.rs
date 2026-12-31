//! An HTTPS server on this computer, with a certificate that nobody else trusts.

#![allow(clippy::unwrap_used)] // a test that cannot have one has failed

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::prelude::{BASE64_STANDARD, Engine as _};
use rustls::NamedGroup;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use ureq::tls::{Certificate, RootCerts};

use crate::Https;
use crate::trusted::Trusted;

/// What the server does when it is asked.
pub enum Reply {
    Sends(Vec<u8>),
    /// Everything after the version, up to the empty line and what comes after it.
    Says(String),
    /// Announces this much and sends no more than this.
    Stops(usize, Vec<u8>),
    /// One byte now and then.
    Drips(Duration),
    Endless,
}

impl Reply {
    /// Nothing but this line and these.
    pub fn head(lines: &str) -> Self {
        Self::Says(format!("{lines}\r\nContent-Length: 0\r\n\r\n"))
    }
}

type Answer = dyn Fn(&str) -> Reply + Send + Sync;

/// An HTTPS server with a certificate that only [`Server::client`] trusts.
pub struct Server {
    pub url: String,
    /// For another program, which reads it from a file (`SSL_CERT_FILE`).
    pub certificate: String,
    roots: RootCerts,
    /// Every request's head, as it came.
    pub requests: Arc<Mutex<Vec<String>>>,
    /// And what was brought with each.
    pub bodies: Arc<Mutex<Vec<Vec<u8>>>>,
    /// How the key of each connection was agreed on.
    pub groups: Arc<Mutex<Vec<Option<NamedGroup>>>>,
}

impl Server {
    pub fn new(answer: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
        let certificate = CertificateDer::from(made.cert.der().to_vec());
        let key = PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
        let roots = vec![Certificate::from_der(&certificate).to_owned()];
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            url: format!(
                "https://localhost:{}",
                listener.local_addr().unwrap().port()
            ),
            certificate: pem(made.cert.der()),
            roots: RootCerts::Specific(Arc::new(roots)),
            requests: Arc::default(),
            bodies: Arc::default(),
            groups: Arc::default(),
        };
        let (requests, groups) = (server.requests.clone(), server.groups.clone());
        let bodies = server.bodies.clone();
        let (config, answer): (_, Arc<Answer>) = (Arc::new(config), Arc::new(answer));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = Arc::clone(&config);
                let (answer, requests, groups) = (answer.clone(), requests.clone(), groups.clone());
                let bodies = bodies.clone();
                thread::spawn(move || {
                    let connection = rustls::ServerConnection::new(config).unwrap();
                    let mut stream = BufReader::new(rustls::StreamOwned::new(connection, stream));
                    let Some(head) = read_head(&mut stream) else {
                        return;
                    };
                    let group = stream.get_ref().conn.negotiated_key_exchange_group();
                    groups.lock().unwrap().push(group.map(|group| group.name()));
                    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                    bodies.lock().unwrap().push(read_body(&mut stream, &head));
                    requests.lock().unwrap().push(head);
                    // The other side may hang up whenever it likes.
                    let _ = send(stream.get_mut(), answer(&path));
                    hang_up_later();
                });
            }
        });
        server
    }

    /// Trusts this server alone, and does not wait long.
    pub fn client(&self, name: &str) -> Https {
        Https {
            name: name.to_owned(),
            trusted: Arc::new(self.trusted()),
            connecting: Duration::from_secs(5),
            silence: Duration::from_millis(500),
        }
    }

    pub(crate) fn trusted(&self) -> Trusted {
        let roots = self.roots.clone();
        Trusted::by(move || roots.clone())
    }

    /// The last request's head, or nothing.
    pub fn last(&self) -> Option<String> {
        self.requests.lock().ok()?.last().cloned()
    }
}

fn pem(certificate: &[u8]) -> String {
    let text = BASE64_STANDARD.encode(certificate);
    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
}

type Tls = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

/// As servers do, unasked, while the other side may be about to ask for the next thing.
#[allow(clippy::disallowed_methods)] // a moment is a moment
fn hang_up_later() {
    thread::sleep(Duration::from_millis(20));
}

fn read_head(stream: &mut BufReader<Tls>) -> Option<String> {
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if stream.read_line(&mut head).ok()? == 0 {
            return None;
        }
    }
    Some(head)
}

/// As long as it says it is, or what there is of it.
fn read_body(stream: &mut BufReader<Tls>, head: &str) -> Vec<u8> {
    let head = head.to_ascii_lowercase();
    let length = head.split("content-length:").nth(1).unwrap_or("0");
    let length = length.lines().next().unwrap_or_default().trim().parse();
    let mut body = vec![];
    let _ = stream.take(length.unwrap_or(0)).read_to_end(&mut body);
    body
}

#[allow(clippy::disallowed_methods)] // a slow server is slow
fn send(stream: &mut Tls, reply: Reply) -> std::io::Result<()> {
    let length = |size: usize| format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
    match reply {
        Reply::Sends(body) => {
            stream.write_all(length(body.len()).as_bytes())?;
            stream.write_all(&body)?;
        }
        Reply::Says(rest) => stream.write_all(format!("HTTP/1.1 {rest}").as_bytes())?,
        Reply::Stops(size, body) => {
            stream.write_all(length(size).as_bytes())?;
            stream.write_all(&body)?;
        }
        Reply::Drips(pause) => {
            stream.write_all(length(1_000_000).as_bytes())?;
            loop {
                stream.write_all(b"x")?;
                stream.flush()?;
                thread::sleep(pause);
            }
        }
        Reply::Endless => {
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
            loop {
                stream.write_all(&[0; 16 * 1024])?;
            }
        }
    }
    stream.flush()
}
