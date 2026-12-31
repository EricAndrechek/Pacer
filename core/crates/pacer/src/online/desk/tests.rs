#![allow(clippy::disallowed_methods)] // the errand's thread, which waits as the daemon's does

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use pacer_ports::testing::MemoryStore;
use pacer_ports::{NetworkError, Question, Reply};
use pacer_source_claude::{Places, Round};

use super::*;

const ADDED: &str = "sk-ant-oat01-MARKER-added-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SETUP: &str = "sk-ant-oat01-MARKER-setup-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
/// A limit of a kind that nobody has: which one it is is not this test's business.
const ANSWER: &str = r#"{"limits":[{"kind":"acme_window","percent":10.0}]}"#;

/// Stands in for Anthropic: what it says to each token, and how often it was asked.
struct Anthropic(BTreeMap<&'static str, (u16, &'static str)>, Arc<Mutex<u32>>);

impl Web for Anthropic {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        *self.1.lock().unwrap() += 1;
        let token = question.token.unwrap().expose();
        let (status, body) = self
            .0
            .get(token)
            .copied()
            .ok_or(NetworkError::Unreachable)?;
        Ok(Reply {
            status,
            headers: vec![("anthropic-organization-id".into(), "acme".into())],
            body: body.into(),
        })
    }
}

fn is_clean(text: &str) -> bool {
    !text.contains("MARKER")
}

#[test]
fn a_token_is_asked_with_once_kept_by_the_errand_and_in_no_answer() {
    let folder = std::env::temp_dir().join(format!("pacer-desk-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let says = [
        (ADDED, (200, ANSWER)),
        (
            SETUP,
            (
                403,
                r#"{"error":{"message":"requires scope user:profile"}}"#,
            ),
        ),
    ];
    let asked = Arc::new(Mutex::new(0));
    let shared = Arc::new(Shared::default());
    let store = Arc::new(MemoryStore::default());
    let desk = Desk {
        shared: Arc::clone(&shared),
        store: store.clone(),
        web: Some(Box::new(Anthropic(says.into(), Arc::clone(&asked)))),
        writer: WriterId::new("w1"),
    };
    let places = Places {
        home: folder.clone(),
        ..Places::default()
    };
    let mut asking = Asking::new(places, None, WriterId::new("w1"), folder.join("asked.json"));
    let now = SystemClock.now();
    shared.looked(&asking, true, now, 0);
    assert!(desk.list().tokens.is_empty() && desk.list().can_add);

    // As the errand does, every few milliseconds here.
    let stop = Arc::new(AtomicBool::new(false));
    let errand = {
        let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
        thread::spawn(move || {
            let mut facts = 0;
            while !stop.load(Ordering::Relaxed) {
                let changes = shared.changes();
                let done = changes.len();
                let mut round = Round::default();
                for change in changes {
                    match change {
                        Change::Add(added) => asking.add(added, &mut round),
                        Change::Remove(id) => drop(asking.remove(&id, None, now, &mut round)),
                    }
                }
                facts += round.facts.len();
                shared.looked(&asking, true, now, done);
                thread::sleep(Duration::from_millis(20));
            }
            facts
        })
    };

    let mut answers = String::new();
    for (token, status) in [("sk-ant-api03-xyz", 400), ("hello", 400), (SETUP, 422)] {
        let refused = desk.add(Secret::new(token.to_owned())).err().unwrap();
        assert_eq!(refused.status, status, "{}", refused.text);
        answers += &refused.text;
    }
    assert!(answers.contains("claude setup-token"), "{answers}");
    assert_eq!(*asked.lock().unwrap(), 1);
    // Again at once: not asked again.
    let again = desk.add(Secret::new(SETUP.to_owned())).err().unwrap();
    assert_eq!(again.status, 429);
    assert_eq!(*asked.lock().unwrap(), 1);

    let (added, status) = desk.add(Secret::new(format!(" {ADDED}\n"))).unwrap();
    assert_eq!((status, added.is_kept), (200, true));
    assert_eq!(added.token.account.as_deref(), Some("acme"));
    assert_eq!(
        (added.token.source, added.token.is_removable),
        ("added", true)
    );
    let fingerprint = added.token.fingerprint.clone();
    answers += &to_json(&added);
    let list = desk.list();
    assert_eq!(list.tokens.len(), 1);
    answers += &to_json(&list);
    // Known already: nobody is asked.
    let (_, status) = desk.add(Secret::new(ADDED.to_owned())).unwrap();
    assert_eq!((status, *asked.lock().unwrap()), (200, 2));

    for (start, status) in [("", 400), ("zz", 400), ("000000", 404)] {
        let refused = desk.remove(start).err().unwrap();
        assert_eq!(refused.status, status, "{start}");
    }
    let (removed, status) = desk.remove(&fingerprint[..5]).unwrap();
    assert_eq!((status, removed.is_done), (200, true));
    assert_eq!(removed.fingerprint, fingerprint);
    assert!(desk.list().tokens.is_empty());
    answers += &to_json(&removed);
    stop.store(true, Ordering::Relaxed);
    assert!(
        errand.join().unwrap() > 0,
        "the readings of the check are kept"
    );
    assert!(is_clean(&answers), "{answers}");
    let kept = std::fs::read_to_string(folder.join("asked.json")).unwrap();
    assert!(is_clean(&kept), "{kept}");

    // After a restart, by the file: taken away a moment ago, and not asked with again yet.
    let shared = Arc::new(Shared::default());
    let desk = Desk {
        shared: Arc::clone(&shared),
        ..desk
    };
    let places = Places {
        home: folder.clone(),
        ..Places::default()
    };
    let asking = Asking::new(places, None, WriterId::new("w1"), folder.join("asked.json"));
    shared.looked(&asking, true, SystemClock.now(), 0);
    let again = desk.add(Secret::new(ADDED.to_owned())).err().unwrap();
    assert_eq!(again.status, 429, "{}", again.text);
    assert_eq!(*asked.lock().unwrap(), 2);
    let _ = std::fs::remove_dir_all(&folder);
}

fn to_json(answer: &impl serde::Serialize) -> String {
    serde_json::to_string(answer).unwrap()
}
