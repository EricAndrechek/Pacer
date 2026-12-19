//! What the tests of the asking share: a home folder with logins, a server that answers for
//! them, and a clock.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use pacer_domain::{Evidence, LoginId};
use pacer_ports::testing::ManualClock;

use super::super::*;
use crate::logins::answer::tests::ANSWER;
use crate::logins::file::tests::login;
use crate::logins::switcher::tests::base64;
use crate::transcript::testing::Folder;

pub const NOW: i64 = 1_797_595_200_000;
pub const SECOND_MS: i64 = 1000;
pub const MINUTE: i64 = 60 * SECOND_MS;
pub const HOUR: i64 = 60 * MINUTE;

/// Stands in for the server: what it says to each token, and who asked when.
#[derive(Default)]
pub struct Server {
    says: Mutex<BTreeMap<String, Result<Reply, NetworkError>>>,
    asked: Mutex<Vec<String>>,
}

impl Server {
    pub fn says(&self, token: &str, reply: Result<Reply, NetworkError>) {
        self.says.lock().unwrap().insert(token.to_owned(), reply);
    }

    pub fn is_of(&self, token: &str, organization: &str) {
        self.says(
            token,
            Ok(Reply {
                status: 200,
                headers: vec![("Anthropic-Organization-Id".into(), organization.into())],
                body: ANSWER.into(),
            }),
        );
    }

    pub fn refuses(&self, token: &str, status: u16) {
        self.says(
            token,
            Ok(Reply {
                status,
                headers: vec![("retry-after".into(), "0".into())],
                body: format!("{{\"error\":\"{token}\"}}").into(),
            }),
        );
    }

    /// The tokens it was asked with since the last time.
    pub fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

impl Web for Server {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        assert_eq!(question.url, "https://api.anthropic.com/api/oauth/usage");
        let has = |name: &str| question.headers.iter().any(|(it, _)| *it == name);
        assert!(has("anthropic-beta") && has("user-agent"));
        let token = question.token.unwrap().expose();
        self.asked.lock().unwrap().push(token.to_owned());
        let says = self.says.lock().unwrap();
        says.get(token)
            .cloned()
            .unwrap_or(Err(NetworkError::Unreachable))
    }
}

pub struct World {
    pub home: Folder,
    pub clock: ManualClock,
    pub server: Server,
    pub asking: Asking,
    pub links: RefCell<Vec<AccountLink>>,
    pub used: Cell<Option<UtcMs>>,
    pub is_online: bool,
    /// All that ever came out.
    pub facts: Vec<Fact>,
    pub says: Vec<String>,
}

impl World {
    pub fn new() -> Self {
        let home = Folder::new();
        home.folder("data");
        Self {
            asking: Self::asking(&home),
            home,
            clock: ManualClock::at(UtcMs(NOW)),
            server: Server::default(),
            links: RefCell::default(),
            used: Cell::new(None),
            is_online: true,
            facts: vec![],
            says: vec![],
        }
    }

    pub fn asking(home: &Folder) -> Asking {
        let places = Places {
            home: home.path().to_owned(),
            ..Places::default()
        };
        let kept = home.path().join("data/asked.json");
        Asking::new(places, None, WriterId::new("w1"), kept)
    }

    pub fn restart(&mut self) {
        self.asking = Self::asking(&self.home);
    }

    pub fn now(&self) -> UtcMs {
        self.clock.now()
    }

    /// Written now, as the clock here has it.
    pub fn put(&self, file: &str, text: &str) {
        let path = self.home.file(file, text);
        self.touch(&path);
    }

    pub fn touch(&self, path: &Path) {
        let at = UNIX_EPOCH + Duration::from_millis(self.now().0 as u64);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    pub fn sign_in(&self, token: &str, more: &str) {
        let until = format!("\"expiresAt\":{}", self.now().0 + 8 * HOUR);
        let text = login(token, more).replace("\"expiresAt\":1797600000000", &until);
        self.put(".claude/.credentials.json", &text);
    }

    pub fn park(&self, number: u64, email: &str, token: &str, more: &str) {
        let until = format!("\"expiresAt\":{}", self.now().0 + 80 * HOUR);
        let text = login(token, more).replace("\"expiresAt\":1797600000000", &until);
        let name = format!(".creds-{number}-{email}.enc");
        let name = format!(".local/share/claude-swap/credentials/{name}");
        self.put(&name, &base64(text.as_bytes()));
    }

    pub fn round(&mut self) -> Vec<Fact> {
        let around = Around {
            clock: &self.clock,
            zone: &Zone::utc(),
            web: self.is_online.then_some(&self.server as &dyn Web),
            links: &|| self.links.borrow().clone(),
            last_use: &|| self.used.get(),
        };
        let round = self.asking.round(&around);
        let mut links = self.links.borrow_mut();
        for fact in &round.facts {
            assert_eq!(fact.check(), Ok(()), "{fact:?}");
            if let Fact::Account(link) = fact {
                links.push(link.clone());
            }
        }
        drop(links);
        self.facts.extend(round.facts.iter().cloned());
        self.says.extend(round.says);
        round.facts
    }

    /// As the daemon does: a look every five seconds. The tokens that were asked with, and
    /// how many seconds after the beginning.
    pub fn run(&mut self, for_ms: i64) -> Vec<(i64, String)> {
        let start = self.now().0;
        let mut asked = vec![];
        for after in (0..for_ms).step_by(5 * SECOND_MS as usize) {
            self.clock.set(UtcMs(start + after));
            self.round();
            let tokens = self.server.asked();
            asked.extend(tokens.into_iter().map(|it| (after / SECOND_MS, it)));
        }
        self.clock.set(UtcMs(start + for_ms));
        asked
    }

    pub fn times(&mut self, for_ms: i64) -> Vec<i64> {
        self.run(for_ms).into_iter().map(|(at, _)| at).collect()
    }
}

/// `(login, account, how long ago it began, evidence, plan)`
pub type Link = (String, String, i64, Evidence, String);

pub fn links(facts: &[Fact], now: UtcMs) -> Vec<Link> {
    let links = facts.iter().filter_map(|fact| match fact {
        Fact::Account(link) => Some((
            link.login.as_ref().map_or("", LoginId::as_str).to_owned(),
            link.account.as_str().to_owned(),
            (now.0 - link.at.0) / SECOND_MS,
            link.evidence.clone(),
            link.plan.clone().unwrap_or_default(),
        )),
        _ => None,
    });
    links.collect()
}

pub fn accounts_read(facts: &[Fact]) -> Vec<(String, String)> {
    let readings = facts.iter().filter_map(|fact| match fact {
        Fact::Limit(reading) => {
            let account = reading.account.as_ref().map_or("", AccountId::as_str);
            Some((reading.source.to_string(), account.to_owned()))
        }
        _ => None,
    });
    let mut all: Vec<_> = readings.collect();
    all.dedup();
    all
}
