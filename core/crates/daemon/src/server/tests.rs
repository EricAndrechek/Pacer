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

/// And of usage, once a forecast of today's spend is.
#[test]
fn whoever_follows_changes_hears_of_usage_once_a_spend_forecast_is_worked_out() {
    let hub = Hub::new(Parts {
        store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
        clock: Arc::new(ManualClock::at(UtcMs(1_772_884_800_000))),
        zone: Box::new(|_| Zone::utc()),
        names: testing::names(),
        about: About::new("0", "w1".to_owned(), &[]),
        token: TokenFile::of("/nowhere".as_ref()),
        switcher: Box::new(Switcher::default),
        say: Box::new(|_| {}),
    });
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
    let hub = Hub::new(Parts {
        store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
        clock: Arc::new(ManualClock::at(UtcMs(1_772_884_800_000))),
        zone: Box::new(|_| Zone::utc()),
        names: testing::names(),
        about: About::new("0", "w1".to_owned(), &[]),
        token: TokenFile::of("/nowhere".as_ref()),
        switcher: Box::new(Switcher::default),
        say: Box::new(|_| {}),
    });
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
