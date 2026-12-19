use std::io::{BufRead as _, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::thread;

use rustls::NamedGroup;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use super::*;
use crate::testing::Folder;

/// What the server does when it is asked.
pub enum Reply {
    Sends(Vec<u8>),
    Says(&'static str),
    /// Announces this much and sends no more than this.
    Stops(usize, Vec<u8>),
    /// One byte now and then.
    Drips(Duration),
    Endless,
}

type Answer = dyn Fn(&str) -> Reply + Send + Sync;

/// An HTTPS server with a certificate that only [`Server::network`] trusts.
pub struct Server {
    pub url: String,
    roots: RootCerts,
    /// Every request's head, as it came.
    pub requests: Arc<Mutex<Vec<String>>>,
    groups: Arc<Mutex<Vec<Option<NamedGroup>>>>,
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

    pub fn network(&self) -> Network {
        let patience = Patience {
            connect: Duration::from_secs(5),
            silence: Duration::from_millis(500),
            feed: Duration::from_secs(5),
            build: Duration::from_secs(2),
        };
        Network::with("0.1.0".parse().unwrap(), self.roots.clone(), patience)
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
        Reply::Says(head) => stream.write_all(format!("HTTP/1.1 {head}\r\n\r\n").as_bytes())?,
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

fn build(server: &Server, path: &str, size: u64) -> (Result<Sha256, NetworkError>, u64) {
    let folder = Folder::new();
    let path_on_disk = folder.path().join("new");
    let mut file = File::create(&path_on_disk).unwrap();
    let url = format!("{}{path}", server.url);
    let result = server
        .network()
        .build(&url, size, &mut file)
        .map_err(|error| match error {
            UpdateError::Network { why, .. } => why,
            other => panic!("{other}"),
        });
    (result, path_on_disk.metadata().unwrap().len())
}

#[test]
fn the_request_says_only_that_a_pacer_asks() {
    let server = Server::new(|_| Reply::Sends(b"feed".to_vec()));
    let url = format!("{}/updates/stable.feed", server.url);
    assert_eq!(server.network().feed(&url).unwrap(), b"feed");

    let requests = server.requests.lock().unwrap();
    let host = server.url.strip_prefix("https://").unwrap();
    let mut lines: Vec<_> = requests[0].trim_end().split("\r\n").collect();
    assert_eq!(lines.remove(0), "GET /updates/stable.feed HTTP/1.1");
    lines.sort_by_key(|line| line.to_lowercase());
    let host = format!("host: {host}");
    assert_eq!(lines, ["accept: */*", &host, "user-agent: Pacer/0.1.0"]);

    let hybrid = Some(NamedGroup::X25519MLKEM768);
    assert_eq!(*server.groups.lock().unwrap(), [hybrid]);
}

#[test]
fn no_more_than_the_signed_size_reaches_the_disk() {
    let server = Server::new(|path| match path {
        "/right" => Reply::Sends(vec![7; 100_000]),
        "/huge" => Reply::Sends(vec![7; 5_000_000]),
        "/endless" => Reply::Endless,
        "/cut" => Reply::Stops(100_000, vec![7; 60_000]),
        _ => Reply::Sends(vec![7; 99_999]),
    });
    let (hash, size) = build(&server, "/right", 100_000);
    assert_eq!((hash, size), (Ok(Sha256::of(&[7; 100_000])), 100_000));
    for path in ["/huge", "/endless", "/cut", "/short"] {
        let (result, size) = build(&server, path, 100_000);
        assert_eq!(result, Err(NetworkError::WrongSize), "{path}");
        assert!(size <= 100_000, "{path}: {size}");
    }
    let endless = server.network().feed(&format!("{}/endless", server.url));
    let why = NetworkError::WrongSize;
    let what = "the update feed";
    assert_eq!(endless, Err(UpdateError::Network { what, why }));
}

#[test]
fn a_server_cannot_keep_us() {
    let server = Server::new(|path| match path {
        "/silent" => Reply::Drips(Duration::from_secs(60)),
        _ => Reply::Drips(Duration::from_millis(50)),
    });
    for path in ["/silent", "/drip"] {
        let (result, _) = build(&server, path, 1_000_000);
        assert_eq!(result, Err(NetworkError::TooSlow), "{path}");
    }
}

#[test]
fn a_redirect_is_followed_to_https_alone() {
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    plain.set_nonblocking(true).unwrap();
    let port = plain.local_addr().unwrap().port();
    let to_http = format!("302 Found\r\nLocation: http://localhost:{port}/right").leak();
    let server = Server::new(|path| match path {
        "/right" => Reply::Sends(vec![7; 10]),
        "/moved" => Reply::Says("302 Found\r\nLocation: /right\r\nContent-Length: 0"),
        "/round" => Reply::Says("302 Found\r\nLocation: /round\r\nContent-Length: 0"),
        "/gone" => Reply::Says("404 Not Found\r\nContent-Length: 0"),
        _ => Reply::Says(to_http),
    });
    assert_eq!(build(&server, "/moved", 10).0, Ok(Sha256::of(&[7; 10])));
    assert_eq!(build(&server, "/http", 10).0, Err(NetworkError::NotSecure));
    assert!(plain.accept().is_err(), "nobody was asked over http");
    assert_eq!(
        build(&server, "/round", 10).0,
        Err(NetworkError::Unreachable)
    );
    assert_eq!(
        build(&server, "/gone", 10).0,
        Err(NetworkError::Status(404))
    );
}

#[test]
fn a_certificate_this_machine_does_not_know_is_refused() {
    let server = Server::new(|_| Reply::Sends(Vec::new()));
    let network = Network::with("0.1.0".parse().unwrap(), RootCerts::WebPki, PATIENCE);
    let why = NetworkError::NotSecure;
    let what = "the update feed";
    assert_eq!(
        network.feed(&server.url),
        Err(UpdateError::Network { what, why })
    );
    assert!(server.requests.lock().unwrap().is_empty());
}
