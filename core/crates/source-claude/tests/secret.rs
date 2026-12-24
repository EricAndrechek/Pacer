//! A token is in what is asked and nowhere else, however it goes.
//!
//! In a file of its own: what a program prints when it panics is caught for all of it.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::backtrace::Backtrace;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::{fs, panic};

use pacer_domain::{UtcMs, WriterId, Zone};
use pacer_ports::testing::{ManualClock, MemoryVault};
use pacer_ports::{NetworkError, Question, Reply, Web};
use pacer_source_claude::{Around, Asking, Places, logins};

/// Nobody's.
const MARKER: &str = "sk-ant-oat01-MARKER-never-to-be-seen";
const NOW: i64 = 1_797_595_200_000;

/// Sees that it is given the token, and then does this.
struct Server(Does);

type Does = fn() -> Result<Reply, NetworkError>;

impl Web for Server {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        assert_eq!(question.token.unwrap().expose(), MARKER);
        assert!(!question.url.contains(MARKER));
        assert!(!format!("{:?}", question.headers).contains(MARKER));
        (self.0)()
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let name = format!("pacer-secret-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(folder.join(".claude")).unwrap();
        Self(folder)
    }

    fn login(&self) {
        let login = format!(
            r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}","refreshToken":"{MARKER}-too",
            "expiresAt":{},"scopes":["user:inference","user:profile"],
            "subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}}}"#,
            NOW + 3_600_000
        );
        fs::write(self.0.join(".claude/.credentials.json"), login).unwrap();
    }

    fn asking(&self) -> (Asking, Places) {
        let places = Places {
            home: self.0.clone(),
            ..Places::default()
        };
        let kept = self.0.join("asked.json");
        let asking = Asking::new(places.clone(), None, WriterId::new("w"), kept);
        (asking, places)
    }

    /// Everything here but the login itself.
    fn rest(&self) -> Vec<Vec<u8>> {
        fn all(folder: &Path, into: &mut Vec<Vec<u8>>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => all(&path, into),
                    false if path.ends_with(".credentials.json") => {}
                    false => into.push(fs::read(&path).unwrap()),
                }
            }
        }
        let mut found = vec![];
        all(&self.0, &mut found);
        found
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_clean(bytes: &[u8]) -> bool {
    // The end of it too: no beginning of a token is shown either.
    !bytes.windows(6).any(|part| part == b"MARKER")
}

#[test]
fn a_token_is_in_the_question_and_nowhere_else() {
    let printed = Arc::new(Mutex::new(String::new()));
    let into = Arc::clone(&printed);
    panic::set_hook(Box::new(move |info| {
        let text = format!("{info}\n{info:?}\n{}\n", Backtrace::force_capture());
        into.lock().unwrap().push_str(&text);
    }));
    let servers: [(&str, Does); 5] = [
        ("panics", || panic!("the server's fault")),
        ("silent", || Err(NetworkError::Unreachable)),
        ("refuses", || {
            Ok(Reply {
                status: 401,
                // Some servers say again what they were told.
                body: format!("invalid token {MARKER}").into_bytes(),
                ..Reply::default()
            })
        }),
        ("odd", || {
            Ok(Reply {
                status: 200,
                headers: vec![("x-echo".into(), MARKER.into())],
                body: format!("[\"{MARKER}\"").into_bytes(),
            })
        }),
        ("answers", || {
            Ok(Reply {
                status: 200,
                headers: vec![("anthropic-organization-id".into(), "o-1".into())],
                body: br#"{"five_hour":{"utilization":10.0,"resets_at":"2026-12-18T15:00:00Z"}}"#
                    .to_vec(),
            })
        }),
    ];
    for (name, server) in servers {
        let folder = Folder::new(name);
        folder.login();
        let (mut asking, places) = folder.asking();
        let clock = ManualClock::at(UtcMs(NOW));
        let vault = MemoryVault::default();
        let mut said = String::new();
        let mut asked = 0;
        for _ in 0..40 {
            let server = Server(server);
            let count = Counted(&server, Mutex::new(0));
            let round = panic::catch_unwind(panic::AssertUnwindSafe(|| {
                asking.round(&Around {
                    clock: &clock,
                    zone: &Zone::utc(),
                    web: Some(&count),
                    keychain: None,
                    links: &Vec::new,
                    vault: Some(&vault),
                    desktop: None,
                    programs: None,
                })
            }));
            asked += *count.1.lock().unwrap();
            if let Ok(round) = round {
                said += &format!(
                    "{round:?}\n{}\n",
                    serde_json::to_string(&round.facts).unwrap()
                );
            }
            clock.set(UtcMs(clock_now(&clock) + 60_000));
        }
        assert!(asked > 0, "{name} was never asked");
        said += &format!(
            "{:?}",
            logins(&places, false, &folder.0.join("asked.json"), UtcMs(NOW))
        );
        // What `pacer tokens` and `/v1/tokens` are made of.
        said += &format!("{:?}", asking.tokens(UtcMs(clock_now(&clock))));
        assert!(said.contains("Ultra"), "{said}");
        assert!(is_clean(said.as_bytes()), "{name}: {said}");
        // The one place that has a copy: never of the token that renews the login.
        let kept = vault.text().unwrap_or_default();
        assert!(!kept.contains(&format!("{MARKER}-too")), "{name}: {kept}");
        assert_eq!(kept.contains(MARKER), name != "refuses", "{name}: {kept}");
        let rest = folder.rest();
        assert!(!rest.is_empty());
        assert!(rest.iter().all(|file| is_clean(file)), "{name}");
    }
    let _ = panic::take_hook();
    let printed = printed.lock().unwrap();
    assert!(printed.contains("the server's fault"), "{printed}");
    assert!(is_clean(printed.as_bytes()), "{printed}");
}

fn clock_now(clock: &ManualClock) -> i64 {
    pacer_ports::Clock::now(clock).0
}

struct Counted<'a>(&'a Server, Mutex<u32>);

impl Web for Counted<'_> {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        *self.1.lock().unwrap() += 1;
        self.0.ask(question)
    }
}
