//! What comes through the door, with an agent that says a word for each fact.

use std::io::Read;
use std::net::TcpStream;
use std::sync::Mutex;

use pacer_api::{About, WindowNames};
use pacer_domain::{Fact, SourceId, UtcMs, WriterId, Zone};
use pacer_ports::testing::{ManualClock, MemoryStore};
use pacer_ports::{Pass, SourceError};

use super::*;
use crate::bell::MOST_PUSHED;
use crate::hub::Parts;
use crate::testing::request;

const NOON: i64 = 1_797_595_200_000;

/// `["r1","r2"]` is two requests. What it was given, it keeps for the test.
#[derive(Default)]
struct Words(Mutex<Vec<String>>);

impl PushSource for Words {
    fn id(&self) -> SourceId {
        SourceId::new("words")
    }

    fn decode(&self, message: &[u8], received: UtcMs) -> Result<(Vec<Fact>, Pass), SourceError> {
        let message = String::from_utf8_lossy(message).into_owned();
        let words: Option<Vec<String>> = serde_json::from_str(&message).ok();
        self.0.lock().unwrap().push(message);
        let words = words.ok_or(SourceError::Failed {
            what: "reading words",
            code: None,
        })?;
        let facts = words
            .iter()
            .map(|id| request(&WriterId::new("w"), id, received.0, None).into());
        Ok((facts.collect(), Pass::default()))
    }
}

struct World {
    hub: Arc<Hub>,
    words: Arc<Words>,
    port: u16,
    said: Arc<Mutex<Vec<String>>>,
}

impl World {
    /// A door without a file, at whatever port is free.
    fn new() -> Self {
        let said = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&said);
        let hub = Hub::new(Parts {
            store: Arc::new(MemoryStore::default()),
            clock: Arc::new(ManualClock::at(UtcMs(NOON))),
            zone: Box::new(|_| Zone::utc()),
            names: WindowNames::new([]),
            about: About::new("0", "w".to_owned(), &[]),
            say: Box::new(move |sentence| log.lock().unwrap().push(sentence.to_owned())),
        });
        let words = Arc::new(Words::default());
        let door = Door::port(0, Some(Secret::new("acme".to_owned()))).unwrap();
        let port = door.number().unwrap();
        say_open(&hub, port);
        let letters = Arc::new(Letters {
            readers: vec![words.clone()],
            room: Arc::default(),
        });
        let inside = Arc::clone(&hub);
        thread::spawn(move || letters.stand_at(door, &inside));
        Self {
            hub,
            words,
            port,
            said,
        }
    }

    fn connect(&self) -> TcpStream {
        TcpStream::connect(("127.0.0.1", self.port)).unwrap()
    }

    /// The status of the answer.
    fn send(&self, request: &str, headers: &str, body: &[u8]) -> u16 {
        let mut line = self.connect();
        let length = body.len();
        let head = format!("{request} HTTP/1.1\r\n{headers}Content-Length: {length}\r\n\r\n");
        line.write_all(head.as_bytes()).unwrap();
        // It need not have listened to the end.
        let _ = line.write_all(body);
        status(line)
    }

    fn post(&self, body: &[u8]) -> u16 {
        self.send("POST /v1/logs", GOOD, body)
    }

    fn refused(&self) -> u64 {
        self.hub.about().telemetry.unwrap().refused
    }

    fn read(&self) -> usize {
        self.words.0.lock().unwrap().len()
    }
}

const GOOD: &str = "Host: 127.0.0.1:7224\r\nAuthorization: Bearer acme\r\n\
                    Content-Type: application/json\r\n";

fn status(mut line: TcpStream) -> u16 {
    let mut answer = String::new();
    line.read_to_string(&mut answer).unwrap();
    answer.split(' ').nth(1).unwrap().parse().unwrap()
}

#[test]
fn what_comes_is_handed_on_to_be_stored() {
    let world = World::new();
    assert_eq!(world.hub.about().telemetry.unwrap().last_received_at, None);
    assert_eq!(world.post(br#"["r1","r2"]"#), 200);
    assert_eq!(world.hub.bell.waiting_since(), Some(UtcMs(NOON)));
    let heard = world.hub.bell.take();
    assert_eq!(heard.pushed.len(), 2);

    let telemetry = world.hub.about().telemetry.unwrap();
    assert!(telemetry.last_received_at.unwrap().ends_with("T12:00:00Z"));
    assert_eq!(telemetry.refused, 0);

    // Nothing that is of use: taken, and nobody is woken.
    world.hub.bell.done();
    assert_eq!(world.post(b"[]"), 200);
    assert_eq!(world.hub.bell.waiting_since(), None);
    assert_eq!(world.said.lock().unwrap().len(), 0);
}

#[test]
fn without_the_token_nothing_is_read_and_nothing_told() {
    let world = World::new();
    let json = "Content-Type: application/json\r\n";
    for (request, headers, says) in [
        ("POST /v1/logs", "", 401),
        ("POST /v1/logs", "Authorization: Bearer acm\r\n", 401),
        ("POST /v1/logs", "Authorization: Bearer acme1\r\n", 401),
        // Not even what there is.
        ("GET /", "", 401),
        ("POST /v1/nope", "", 401),
        // A web page, also one that knows it.
        (
            "POST /v1/logs",
            "Authorization: Bearer acme\r\nHost: evil.example\r\n",
            403,
        ),
        (
            "POST /v1/logs",
            "Authorization: Bearer acme\r\nOrigin: https://evil.example\r\n",
            403,
        ),
    ] {
        let headers = format!("{headers}{json}");
        assert_eq!(
            world.send(request, &headers, br#"["r1"]"#),
            says,
            "{request} {headers}"
        );
    }
    assert_eq!(world.refused(), 7);
    assert_eq!(world.read(), 0);
    // Nor is anything answered here that is asked at the other doors.
    assert_eq!(world.send("GET /v1/snapshot", GOOD, b""), 404);
    assert_eq!(world.send("GET /v1/logs", GOOD, b""), 405);
}

#[test]
fn what_cannot_be_read_is_refused_and_not_repeated() {
    let world = World::new();
    let secret = br#"["what I typed"#;
    assert_eq!(world.post(secret), 400);
    let packed = format!("{GOOD}Content-Encoding: gzip\r\n");
    assert_eq!(world.send("POST /v1/logs", &packed, b"\x1f\x8b"), 415);
    let other = GOOD.replace("application/json", "application/x-protobuf");
    assert_eq!(world.send("POST /v1/logs", &other, b"\x0a"), 415);
    let exact = GOOD.replace("application/json", "Application/JSON; charset=utf-8");
    assert_eq!(world.send("POST /v1/logs", &exact, b"[]"), 200);

    let raw = |headers: &str| {
        let mut line = world.connect();
        let head = format!("POST /v1/logs HTTP/1.1\r\n{GOOD}{headers}\r\n");
        line.write_all(head.as_bytes()).unwrap();
        line.shutdown(std::net::Shutdown::Write).unwrap();
        status(line)
    };
    assert_eq!(raw("Transfer-Encoding: chunked\r\n"), 411);
    assert_eq!(raw("Content-Length: five\r\n"), 400);
    assert_eq!(raw("Content-Length: 5\r\nContent-Length: 6\r\n"), 400);
    assert_eq!(raw("Content-Length: 4194305\r\n"), 413);
    assert_eq!(raw("Content-Length: 99999999999999999999\r\n"), 413);
    assert!(world.said.lock().unwrap().is_empty());
    assert!(world.hub.bell.take().is_empty());
}

#[test]
fn a_message_too_large_is_told_so_although_it_is_still_being_sent() {
    let world = World::new();
    let huge = vec![b' '; LARGEST + 1];
    assert_eq!(world.post(&huge), 413);
    assert_eq!(world.read(), 0);
    // And one that is just small enough, in many pieces.
    let mut large = vec![b' '; LARGEST];
    large[..6].copy_from_slice(br#"["r1"]"#);
    assert_eq!(world.post(&large), 200);
}

#[test]
fn what_is_being_read_at_once_has_an_end() {
    let world = World::new();
    let mut begun = vec![];
    for _ in 0..LARGEST_TOGETHER / LARGEST {
        let mut line = world.connect();
        let head = format!("POST /v1/logs HTTP/1.1\r\n{GOOD}Content-Length: {LARGEST}\r\n\r\n[");
        line.write_all(head.as_bytes()).unwrap();
        begun.push(line);
    }
    // Whether all of them are in cannot be seen from here.
    while world.post(br#"["r1"]"#) == 200 {
        thread::yield_now();
    }
    // They went away in the middle of it.
    drop(begun);
    while world.post(br#"["r1"]"#) != 200 {
        thread::yield_now();
    }
}

#[test]
fn a_flood_fills_the_queue_and_no_more() {
    let world = World::new();
    let many: Vec<_> = (0..1000).map(|n| format!("r{n}")).collect();
    let many = serde_json::to_vec(&many).unwrap();
    let says: Vec<_> = (0..6).map(|_| world.post(&many)).collect();
    assert_eq!(says, [200, 200, 200, 200, 503, 503]);
    let heard = world.hub.bell.take();
    assert!(heard.pushed.len() <= MOST_PUSHED);
    // Once they are on their way to the store there is room again.
    assert_eq!(world.post(&many), 200);
}

#[test]
fn a_token_is_made_once_and_for_nobody_else_to_read() {
    let folder = std::env::temp_dir().join(format!("pacer-intake-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let secret = |text: &str| Secret::new(text.to_owned());
    assert!(Intake::read(&folder).unwrap().is_none());

    // Whoever has the first port keeps it.
    let _taken = TcpListener::bind((Ipv4Addr::LOCALHOST, FIRST_PORT));
    let made = Intake::make(&folder, secret("acme")).unwrap();
    assert!((FIRST_PORT + 1..FIRST_PORT + PORTS).contains(&made.port));
    let again = Intake::make(&folder, secret("other")).unwrap();
    assert_eq!((again.port, again.token.expose()), (made.port, "acme"));

    let file = folder.join(FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for broken in [
        "",
        "{",
        "{}",
        r#"{"port":0,"token":"a"}"#,
        r#"{"port":1,"token":""}"#,
    ] {
        fs::write(&file, broken).unwrap();
        let error = Intake::read(&folder).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidData, "{broken}");
        // What somebody has in it is not overwritten.
        assert!(Intake::make(&folder, secret("acme")).is_err());
    }
    fs::remove_dir_all(&folder).unwrap();
}
