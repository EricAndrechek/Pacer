use std::net::TcpListener;

pub use pacer_online::testing::{Reply, Server};

use super::*;
use crate::testing::Folder;

pub fn network(server: &Server) -> Network {
    Network {
        https: server.client("Pacer/0.1.0"),
        patience: Patience {
            feed: Duration::from_secs(5),
            build: Duration::from_secs(2),
        },
    }
}

fn build(server: &Server, path: &str, size: u64) -> (Result<Sha256, NetworkError>, u64) {
    let folder = Folder::new();
    let path_on_disk = folder.path().join("new");
    let mut file = File::create(&path_on_disk).unwrap();
    let url = format!("{}{path}", server.url);
    let result = network(server)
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
    assert_eq!(network(&server).feed(&url).unwrap(), b"feed");

    let requests = server.requests.lock().unwrap();
    let host = server.url.strip_prefix("https://").unwrap();
    let mut lines: Vec<_> = requests[0].trim_end().split("\r\n").collect();
    assert_eq!(lines.remove(0), "GET /updates/stable.feed HTTP/1.1");
    lines.sort_by_key(|line| line.to_lowercase());
    let host = format!("host: {host}");
    assert_eq!(lines, ["accept: */*", &host, "user-agent: Pacer/0.1.0"]);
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
    let endless = network(&server).feed(&format!("{}/endless", server.url));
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
    let to_http = format!("302 Found\r\nLocation: http://localhost:{port}/right");
    let server = Server::new(move |path| match path {
        "/right" => Reply::Sends(vec![7; 10]),
        "/moved" => Reply::head("302 Found\r\nLocation: /right"),
        "/round" => Reply::head("302 Found\r\nLocation: /round"),
        "/gone" => Reply::head("404 Not Found"),
        _ => Reply::head(&to_http),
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
