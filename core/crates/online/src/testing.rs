//! An HTTPS server on this computer, with a certificate that nobody else trusts.

#![allow(clippy::unwrap_used)] // a test that cannot have one has failed

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rustls::NamedGroup;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use ureq::tls::{Certificate, RootCerts};

use crate::Https;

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
    roots: RootCerts,
    /// Every request's head, as it came.
    pub requests: Arc<Mutex<Vec<String>>>,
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
            roots: RootCerts::Specific(Arc::new(roots)),
            requests: Arc::default(),
            groups: Arc::default(),
        };
        let (requests, groups) = (server.requests.clone(), server.groups.clone());
        let (config, answer): (_, Arc<Answer>) = (Arc::new(config), Arc::new(answer));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let config = Arc::clone(&config);
                let (answer, requests, groups) = (answer.clone(), requests.clone(), groups.clone());
                thread::spawn(move || {
                    let connection = rustls::ServerConnection::new(config).unwrap();
                    let mut stream = BufReader::new(rustls::StreamOwned::new(connection, stream));
                    let Some(head) = read_head(&mut stream) else {
                        return;
                    };
                    let group = stream.get_ref().conn.negotiated_key_exchange_group();
                    groups.lock().unwrap().push(group.map(|group| group.name()));
                    let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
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
            trusted: Some(self.roots.clone()),
            connecting: Duration::from_secs(5),
            silence: Duration::from_millis(500),
        }
    }

    /// The last request's head, or nothing.
    pub fn last(&self) -> Option<String> {
        self.requests.lock().ok()?.last().cloned()
    }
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
