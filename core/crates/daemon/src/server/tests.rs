use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use pacer_api::About;
use pacer_domain::{Switcher, UtcMs, WriterId, Zone};
use pacer_ports::testing::{ManualClock, MemoryStore, SetForecasts, SetSpend};

use super::*;
use crate::hub::Parts;
use crate::testing;
use crate::token::TokenFile;

type Tell = Box<dyn Fn() + Send + Sync>;

/// What a connection was told, as it was.
struct Told(Sender<Vec<u8>>);

impl io::Read for Told {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
}

impl io::Write for Told {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        let _ = self.0.send(piece.to_vec());
        Ok(piece.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Line for Told {
    fn patience(&self, _: Duration) -> io::Result<()> {
        Ok(())
    }
}

/// The events that came next, until one about `topic`.
fn until(told: &Receiver<Vec<u8>>, topic: &str) -> String {
    let mut all = String::new();
    while !all.contains(&format!("\"{topic}\"")) {
        let piece = told.recv_timeout(Duration::from_secs(10)).unwrap();
        all.push_str(&String::from_utf8(piece).unwrap());
    }
    all
}

fn hub() -> Arc<Hub> {
    Hub::new(Parts {
        store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
        clock: Arc::new(ManualClock::at(UtcMs(1_772_884_800_000))),
        zone: Box::new(|_| Zone::utc()),
        names: testing::names(),
        about: About::new("0", "w1".to_owned(), &[]),
        token: TokenFile::of("/nowhere".as_ref()),
        switcher: Box::new(Switcher::default),
        say: Box::new(|_| {}),
    })
}

/// And of usage, once a forecast of today's spend is.
#[test]
fn whoever_follows_changes_hears_of_usage_once_a_spend_forecast_is_worked_out() {
    let hub = hub();
    let worked_out: Arc<Mutex<Option<Tell>>> = Arc::default();
    let keep = Arc::clone(&worked_out);
    hub.forecast_spend_with(|told| {
        *keep.lock().unwrap() = Some(told);
        Box::new(SetSpend::default())
    });
    let (send, told) = channel();
    let follows = Arc::clone(&hub);
    let following = thread::spawn(move || {
        changes(&mut Told(send), &follows, "since=0", &|| true).unwrap();
    });
    let first = until(&told, "topics");
    assert!(!first.contains("usage"), "{first}");
    (worked_out.lock().unwrap().as_ref().unwrap())();
    let next = until(&told, "usage");
    assert!(next.contains(r#""topics":["usage"]"#), "{next}");
    hub.stop();
    following.join().unwrap();
}

#[test]
fn whoever_follows_changes_hears_of_limits_once_a_forecast_is_worked_out() {
    let hub = hub();
    let worked_out: Arc<Mutex<Option<Tell>>> = Arc::default();
    let keep = Arc::clone(&worked_out);
    hub.forecast_with(|told| {
        *keep.lock().unwrap() = Some(told);
        Box::new(SetForecasts::default())
    });
    let (send, told) = channel();
    let follows = Arc::clone(&hub);
    let following = thread::spawn(move || {
        changes(&mut Told(send), &follows, "since=0", &|| true).unwrap();
    });
    let first = until(&told, "topics");
    assert!(!first.contains("limits"), "{first}");
    (worked_out.lock().unwrap().as_ref().unwrap())();
    let next = until(&told, "limits");
    assert!(next.contains(r#""topics":["limits"]"#), "{next}");
    hub.stop();
    following.join().unwrap();
}

/// The owner's socket, in a folder of its own, answered by `hub` until it is dropped.
#[cfg(unix)]
struct Socket {
    folder: std::path::PathBuf,
    standing: Option<Standing>,
}

#[cfg(unix)]
impl Socket {
    fn new(test: &str, hub: &Arc<Hub>) -> Self {
        let name = format!("pacer-server-{}-{test}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let door = Door::socket(&folder.join("s")).unwrap();
        let standing = Some(Server::new(hub).answer_at(door).unwrap());
        Self { folder, standing }
    }

    fn connect(&self) -> std::os::unix::net::UnixStream {
        std::os::unix::net::UnixStream::connect(self.folder.join("s")).unwrap()
    }

    /// The whole answer to `GET path`.
    fn get(&self, path: &str) -> String {
        use std::io::{Read, Write};

        let mut line = self.connect();
        let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        line.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        line.read_to_string(&mut answer).unwrap();
        answer
    }
}

#[cfg(unix)]
impl Drop for Socket {
    fn drop(&mut self) {
        if let Some(standing) = self.standing.take() {
            standing.close();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[cfg(unix)]
#[test]
fn the_socket_is_its_owners_alone_and_nothing_is_left_beside_it() {
    use std::os::unix::fs::PermissionsExt;

    let folder = std::env::temp_dir().join(format!("pacer-door-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("pacer.sock");
    // What killed daemons left: one of an earlier version, and one of this.
    for left in [false, true] {
        let new = folder.join("pacer.new");
        let at = if left { new.join("s") } else { new };
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        drop(std::os::unix::net::UnixListener::bind(&at).unwrap());
        let door = Door::socket(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let mut names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["pacer.sock"]);
        drop(door);
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// Each takes a thread for its seconds, as before, and nobody else waits for one.
#[cfg(unix)]
#[test]
#[allow(clippy::disallowed_methods)] // how long an answer takes
fn whoever_says_nothing_keeps_nobody_waiting() {
    use std::io::Write;
    use std::time::Instant;

    let hub = hub();
    let socket = Socket::new("silent", &hub);
    let mut silent: Vec<_> = (0..20).map(|_| socket.connect()).collect();
    for line in &mut silent {
        line.write_all(b"GET /").unwrap();
    }
    let start = Instant::now();
    for path in ["/", "/healthz", "/"] {
        let answer = socket.get(path);
        assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    }
    let took = start.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    drop(socket);
    hub.stop();
}

#[cfg(unix)]
#[test]
fn requests_are_counted_by_door_and_route() {
    let hub = hub();
    let socket = Socket::new("counted", &hub);
    let count = |route: &str| {
        let answer = socket.get("/");
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        let about: serde_json::Value = serde_json::from_str(body).unwrap();
        about["requests"]["socket"][route]
            .as_u64()
            .unwrap_or_default()
    };
    // Others in this process count as well.
    let before = (count("/healthz"), count("other"));
    for path in ["/healthz", "/healthz?x", "/nope", "/v1/nope"] {
        socket.get(path);
    }
    let after = (count("/healthz"), count("other"));
    assert!(after.0 >= before.0 + 2, "{before:?} {after:?}");
    assert!(after.1 >= before.1 + 2, "{before:?} {after:?}");
    drop(socket);
    hub.stop();
}
