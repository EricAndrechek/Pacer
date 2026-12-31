use std::net::TcpListener;

use pacer_ports::Secret;
use rustls::NamedGroup;

use super::*;
use crate::testing::{Reply as Answer, Server};

fn about(url: &str) -> Question<'_> {
    Question {
        url,
        token: None,
        headers: &[],
        longest: 1000,
        patience: Duration::from_secs(5),
    }
}

fn lines(head: &str) -> Vec<&str> {
    let mut lines: Vec<_> = head.trim_end().split("\r\n").collect();
    lines[1..].sort_by_key(|line| line.to_lowercase());
    lines
}

#[test]
fn what_is_asked_is_what_the_caller_says() {
    let server = Server::new(|_| {
        Answer::Says("200 OK\r\nX-Who: acme\r\nContent-Length: 2\r\n\r\nhi".to_owned())
    });
    let url = format!("{}/usage", server.url);
    let token = Secret::new("marker-token".into());
    let reply = server.client("Pacer/1").ask(&Question {
        token: Some(&token),
        headers: &[("Accept", "application/json"), ("User-Agent", "other/2")],
        ..about(&url)
    });
    let reply = reply.unwrap();
    assert_eq!((reply.status, &*reply.body), (200, &b"hi"[..]));
    assert_eq!(reply.header("x-who"), Some("acme"));
    let host = format!("host: {}", server.url.strip_prefix("https://").unwrap());
    let head = server.last().unwrap();
    let expected = [
        "GET /usage HTTP/1.1",
        "accept: application/json",
        "authorization: Bearer marker-token",
        &host,
        "user-agent: other/2",
    ];
    assert_eq!(lines(&head), expected);
    let hybrid = Some(NamedGroup::X25519MLKEM768);
    assert_eq!(*server.groups.lock().unwrap(), [hybrid]);
}

#[test]
fn a_refusal_is_an_answer() {
    let server = Server::new(|_| Answer::head("429 Too Many Requests\r\nRetry-After: 0"));
    let reply = server.client("Pacer/1").ask(&about(&server.url)).unwrap();
    assert_eq!(
        (reply.status, reply.header("retry-after")),
        (429, Some("0"))
    );
}

/// A token must not be where a server, or who took its place, points to.
#[test]
fn a_token_goes_nowhere_else() {
    let other = Server::new(|_| Answer::Sends(b"mine".to_vec()));
    let to = format!("302 Found\r\nLocation: {}/take", other.url);
    let first = Server::new(move |path| match path {
        "/here" => Answer::head("302 Found\r\nLocation: /there"),
        "/there" => Answer::Sends(b"there".to_vec()),
        _ => Answer::head(&to),
    });
    let token = Secret::new("marker-token".into());
    for path in ["/here", "/away"] {
        let url = format!("{}{path}", first.url);
        let question = Question {
            token: Some(&token),
            ..about(&url)
        };
        let reply = first.client("Pacer/1").ask(&question).unwrap();
        assert_eq!((reply.status, &*reply.body), (302, &b""[..]), "{path}");
    }
    assert_eq!(other.last(), None);
    assert_eq!(first.requests.lock().unwrap().len(), 2);
    // Without one, it is followed.
    let url = format!("{}/here", first.url);
    let reply = first.client("Pacer/1").ask(&about(&url)).unwrap();
    assert_eq!(reply.body, b"there");
}

#[test]
fn a_token_that_is_no_header_is_not_sent() {
    let server = Server::new(|_| Answer::Sends(vec![]));
    let token = Secret::new("marker\r\nX-Other: 1".into());
    let question = Question {
        token: Some(&token),
        ..about(&server.url)
    };
    let error = server.client("Pacer/1").ask(&question).unwrap_err();
    assert_eq!(error, NetworkError::Unreachable);
    assert_eq!(server.last(), None);
}

#[test]
fn a_long_or_slow_answer_is_none() {
    let server = Server::new(|path| match path {
        "/long" => Answer::Sends(vec![7; 1000]),
        "/endless" => Answer::Endless,
        "/cut" => Answer::Stops(500, vec![7; 100]),
        "/silent" => Answer::Drips(Duration::from_secs(60)),
        "/drip" => Answer::Drips(Duration::from_millis(50)),
        _ => Answer::Sends(vec![7; 999]),
    });
    let ask = |path: &str| {
        let url = format!("{}{path}", server.url);
        let patience = Duration::from_secs(1);
        let question = Question {
            patience,
            ..about(&url)
        };
        server
            .client("Pacer/1")
            .ask(&question)
            .map(|r| r.body.len())
    };
    assert_eq!(ask("/"), Ok(999));
    for path in ["/long", "/endless", "/cut"] {
        assert_eq!(ask(path), Err(NetworkError::WrongSize), "{path}");
    }
    for path in ["/silent", "/drip"] {
        assert_eq!(ask(path), Err(NetworkError::TooSlow), "{path}");
    }
}

#[test]
fn nobody_is_asked_without_tls_or_with_a_certificate_nobody_knows() {
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    plain.set_nonblocking(true).unwrap();
    let url = format!("http://localhost:{}", plain.local_addr().unwrap().port());
    let error = Https::new("Pacer/1").ask(&about(&url)).unwrap_err();
    assert_eq!(error, NetworkError::NotSecure);
    assert!(plain.accept().is_err());

    let server = Server::new(|_| Answer::Sends(vec![]));
    let stranger = Https {
        trusted: Arc::new(Trusted::by(|| RootCerts::WebPki)),
        ..Https::new("Pacer/1")
    };
    let error = stranger.ask(&about(&server.url)).unwrap_err();
    assert_eq!(error, NetworkError::NotSecure);
    assert_eq!(server.last(), None);
}

#[test]
fn what_is_brought_arrives_as_it_is_and_goes_nowhere_else() {
    let other = Server::new(|_| Answer::Sends(vec![]));
    let to = format!("307 Temporary Redirect\r\nLocation: {}/take", other.url);
    let server = Server::new(move |path| match path {
        "/away" => Answer::head(&to),
        "/full" => Answer::head("429 Too Many Requests\r\nRetry-After: 60"),
        "/endless" => Answer::Endless,
        _ => Answer::Sends(b"thanks".to_vec()),
    });
    let body: Vec<u8> = (0..40_000_u32).map(|number| number as u8).collect();
    let bring = |path: &str| {
        let letter = Letter {
            url: &format!("{}{path}", server.url),
            headers: &[("content-type", "application/json"), ("x-key", "abc")],
            body: &body,
            patience: Duration::from_secs(5),
        };
        server.client("Pacer/1").post(&letter).unwrap()
    };
    assert_eq!(bring("/batch/").status, 200);
    let host = format!("host: {}", server.url.strip_prefix("https://").unwrap());
    let head = server.last().unwrap();
    let expected = [
        "POST /batch/ HTTP/1.1",
        "accept: */*",
        "content-length: 40000",
        "content-type: application/json",
        &host,
        "user-agent: Pacer/1",
        "x-key: abc",
    ];
    assert_eq!(lines(&head), expected);
    assert_eq!(server.bodies.lock().unwrap()[0], body);
    let full = bring("/full");
    assert_eq!((full.status, full.header("retry-after")), (429, Some("60")));
    assert_eq!(bring("/endless").status, 200);
    assert_eq!(bring("/away").status, 307);
    assert_eq!(other.last(), None);
}

#[test]
fn another_program_can_be_told_to_trust_the_test_server() {
    let server = Server::new(|_| Answer::Sends(vec![]));
    let body = server.certificate.lines().nth(1).unwrap();
    let body = base64::prelude::Engine::decode(&base64::prelude::BASE64_STANDARD, body).unwrap();
    let certificate = rustls::pki_types::CertificateDer::from(body);
    assert!(rustls::RootCertStore::empty().add(certificate).is_ok());
}
