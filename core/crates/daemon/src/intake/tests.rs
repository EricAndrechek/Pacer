//! What comes through the door, with an agent that says a word for each fact.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Mutex;

use pacer_api::{About, WindowNames};
use pacer_domain::{SourceId, Switcher, UtcMs, WriterId, Zone};
use pacer_ports::testing::{ManualClock, MemoryStore};
use pacer_ports::{SourceError, Told};

use super::*;
use crate::bell::MOST_PUSHED;
use crate::hub::Parts;
use crate::testing::request;
use crate::token::TokenFile;

const NOON: i64 = 1_797_595_200_000;

/// `["r1","r2"]` is two requests. What it was given, it keeps for the test.
#[derive(Default)]
struct Words(Mutex<Vec<String>>);

impl PushSource for Words {
    fn id(&self) -> SourceId {
        SourceId::new("words")
    }

    fn decode(&self, message: &[u8], received: UtcMs) -> Result<Told, SourceError> {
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
        Ok(Told {
            facts: facts.collect(),
            missed: vec![],
        })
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
            token: TokenFile::of("/nowhere".as_ref()),
            switcher: Box::new(Switcher::default),
            say: Box::new(move |sentence| log.lock().unwrap().push(sentence.to_owned())),
        });
        let words = Arc::new(Words::default());
        let door = Door::for_telemetry(0, secret("acme")).unwrap();
        let port = door.at().unwrap().port();
        say_open(&hub, port);
        let readers: Arc<[Arc<dyn PushSource>]> = Arc::new([words.clone()]);
        let _standing = Letters::new(&readers).receive(door, &hub).unwrap();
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
        // All of it can be sent, whatever the answer is.
        line.write_all(body).unwrap();
        status(line)
    }

    fn post(&self, body: &[u8]) -> u16 {
        self.send("POST /v1/logs", GOOD, body)
    }

    fn refused(&self) -> u64 {
        self.hub.about().telemetry.unwrap().refused
    }

    fn dropped(&self) -> u64 {
        self.hub.about().telemetry.unwrap().dropped
    }

    fn read(&self) -> usize {
        self.words.0.lock().unwrap().len()
    }
}

const GOOD: &str = "Host: 127.0.0.1:7224\r\nX-Pacer-Token: acme\r\n\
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
        ("POST /v1/logs", "x-pacer-token: acm\r\n", 401),
        ("POST /v1/logs", "x-pacer-token: acme1\r\n", 401),
        // That one is for whoever else a person's telemetry goes to.
        ("POST /v1/logs", "Authorization: Bearer acme\r\n", 401),
        // Not even what there is.
        ("GET /", "", 401),
        ("POST /v1/nope", "", 401),
        // A web page, also one that knows it.
        (
            "POST /v1/logs",
            "x-pacer-token: acme\r\nHost: evil.example\r\n",
            403,
        ),
        (
            "POST /v1/logs",
            "x-pacer-token: acme\r\nOrigin: https://evil.example\r\n",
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
    assert_eq!(world.refused(), 8);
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
    // Also when there is far more to come than would ever be taken.
    for size in [LARGEST + 1, 4 * LARGEST] {
        assert_eq!(world.post(&vec![b' '; size]), 413);
    }
    assert_eq!(world.read(), 0);
    // And one that is just small enough, in many pieces.
    let mut large = vec![b' '; LARGEST];
    large[..6].copy_from_slice(br#"["r1"]"#);
    assert_eq!(world.post(&large), 200);
}

#[test]
fn what_is_being_read_at_once_has_an_end_and_nobody_waits_for_it() {
    let world = World::new();
    let mut begun = vec![];
    for _ in 0..LARGEST_TOGETHER / LARGEST {
        let mut line = world.connect();
        let head = format!("POST /v1/logs HTTP/1.1\r\n{GOOD}Content-Length: {LARGEST}\r\n\r\n[");
        line.write_all(head.as_bytes()).unwrap();
        begun.push(line);
    }
    // Whether all of them are in cannot be seen from here.
    while world.dropped() == 0 {
        assert_eq!(world.post(br#"["r1"]"#), 200);
    }
    // They went away in the middle of it.
    drop(begun);
    let read = world.read();
    while world.read() == read {
        assert_eq!(world.post(br#"["r1"]"#), 200);
    }
}

#[test]
fn a_flood_fills_the_queue_and_is_told_that_all_is_well() {
    let world = World::new();
    let many: Vec<_> = (0..1000).map(|n| format!("r{n}")).collect();
    let many = serde_json::to_vec(&many).unwrap();
    assert!((0..6).all(|_| world.post(&many) == 200));
    assert_eq!((world.dropped(), world.refused()), (2, 0));
    let heard = world.hub.bell.take();
    assert!(heard.pushed.len() <= MOST_PUSHED);
    // Once they are on their way to the store there is room again.
    assert_eq!(world.post(&many), 200);
    assert_eq!(world.dropped(), 2);
}

/// Any program on this computer can come and say nothing.
#[test]
fn who_says_nothing_keeps_out_nobody_who_has_the_token() {
    let world = World::new();
    let mut silent: Vec<_> = (0..3 * MOST).map(|_| world.connect()).collect();
    // One that has got as far as that has no token.
    let head = format!("POST /v1/logs HTTP/1.1\r\nContent-Length: {LARGEST}\r\n\r\n[");
    for line in &mut silent[2 * MOST..] {
        line.write_all(head.as_bytes()).unwrap();
    }
    for _ in 0..MOST {
        assert_eq!(world.post(br#"["r1"]"#), 200);
    }
    assert_eq!(world.read(), MOST);
    assert_eq!(world.dropped(), 0);
    // The first had to go, and the clock here stands still.
    assert_eq!(status(silent.swap_remove(0)), 408);
}

#[test]
fn one_more_than_can_be_there_is_answered_at_once() {
    let world = World::new();
    let head = format!("POST /v1/logs HTTP/1.1\r\n{GOOD}Content-Length: 9\r\n\r\n[");
    let mut begun = vec![];
    // Whether they have shown their token already cannot be seen from here.
    while world.dropped() == 0 {
        let mut line = world.connect();
        // The one too many may be gone before it has said a word.
        let _ = line.write_all(head.as_bytes());
        begun.push(line);
    }
    let dropped = world.dropped();
    // Without having said a word.
    assert_eq!(status(world.connect()), 200);
    assert!(world.dropped() > dropped);
    drop(begun);
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("pacer-intake-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn secret(text: &str) -> Secret {
    Secret::new(text.to_owned())
}

#[test]
fn an_intake_is_kept_for_nobody_else_to_read() {
    let folder = Folder::new("kept");
    assert!(Intake::read(&folder.0).unwrap().is_none());
    let made = Intake::find(1, secret("acme")).unwrap();
    made.write(&folder.0).unwrap();
    assert!(
        Intake::read(&folder.0)
            .unwrap()
            .is_some_and(|it| it == made)
    );

    let (port, headers) = (folder.0.join(FILE), Intake::headers(&folder.0));
    let shown = fs::read_to_string(&headers).unwrap();
    assert_eq!(shown, r#"{"x-pacer-token":"acme"}"#);
    assert!(!fs::read_to_string(&port).unwrap().contains("acme"));
    #[cfg(unix)]
    for file in [&port, &headers] {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    for (file, broken) in [
        (&port, ""),
        (&port, "{"),
        (&port, "{}"),
        (&port, r#"{"port":0}"#),
        (&headers, ""),
        (&headers, "{}"),
        (&headers, r#"{"x-pacer-token":""}"#),
        (&headers, r#"{"x-pacer-token":"acme", nobody reads this"#),
    ] {
        made.write(&folder.0).unwrap();
        fs::write(file, broken).unwrap();
        let error = Intake::read(&folder.0).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::InvalidData, "{broken}");
        assert!(!error.to_string().contains("acme"), "{error}");
    }
    // Ended in the middle, it is not as if there were nothing.
    fs::remove_file(&headers).unwrap();
    assert!(Intake::read(&folder.0).is_err());
    made.write(&folder.0).unwrap();
    Intake::remove(&folder.0).unwrap();
    Intake::remove(&folder.0).unwrap();
    assert!(Intake::read(&folder.0).unwrap().is_none());
    assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);
}

#[test]
fn each_person_gets_a_port_that_is_free() {
    let port = |user| Intake::find(user, secret("acme")).unwrap().port;
    let all = FIRST_PORT..FIRST_PORT + PORTS;
    // Other programs of this computer may have some.
    let (one, other) = (port(1000), port(1001));
    assert!(all.contains(&one) && all.contains(&other));
    let _taken = TcpListener::bind((Ipv4Addr::LOCALHOST, one)).unwrap();
    assert!(!is_free(one));
    assert_ne!(port(1000), one);
    assert!(all.contains(&port(u32::MAX)));
}

#[test]
fn the_door_is_where_the_folder_says_and_closes_with_it() {
    let folder = Folder::new("door");
    let world = World::new();
    let hub = &world.hub;
    let port = || hub.about().telemetry.map(|telemetry| telemetry.port);
    hub.telemetry(|telemetry| *telemetry = None);
    take_telemetry(&folder.0, &[], hub).unwrap();
    let reaches = |wanted: Option<u16>| {
        let looks = (0..200).any(|_| {
            hub.bell.pause(AGAIN);
            port() == wanted
        });
        assert!(looks, "never {wanted:?}");
    };
    let free = |than| {
        let mut all = (0..).map(|user| Intake::find(user, secret("acme")).unwrap());
        all.find(|it| it.port != than).unwrap()
    };
    let one = free(0);
    one.write(&folder.0).unwrap();
    reaches(Some(one.port));
    assert!(!is_free(one.port));
    let other = free(one.port);
    other.write(&folder.0).unwrap();
    reaches(Some(other.port));
    assert!(is_free(one.port));
    hub.stop();
}
