//! What the tests of the asking share: a home folder with logins, a server that answers for
//! them, and a clock.

use std::fs::{self, File};
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use pacer_domain::{Evidence, Extras, LoginId, Request, RequestId, SourceId, Tokens};
use pacer_ports::testing::{FlatRules, ManualClock, MemoryKeychain, MemoryStore, MemoryVault};
use pacer_ports::{Batch, Store as _, Views as _, WriterRole};

use super::super::*;
use crate::logins::answer::tests::ANSWER;
use crate::logins::file::tests::login;
use crate::logins::keychain::SERVICE;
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
    /// What its own clock shows, if it says that.
    pub now: Mutex<Option<UtcMs>>,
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
        let mut reply = says.get(token).cloned();
        if let (Some(Ok(reply)), Some(now)) = (&mut reply, *self.now.lock().unwrap()) {
            reply.headers.push(("Date".into(), http_date(now)));
        }
        reply.unwrap_or(Err(NetworkError::Unreachable))
    }
}

/// In the form that [`answer::date`] reads.
fn http_date(at: UtcMs) -> String {
    let day = Zone::utc().day_of(at).to_string();
    let (year, month, day) = (&day[..4], day[5..7].parse::<usize>().unwrap(), &day[8..]);
    let names = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let month = &names[3 * month - 3..3 * month];
    let minute = Zone::utc().minute_of_day(at);
    let (hour, minute, second) = (minute / 60, minute % 60, at.0 / 1000 % 60);
    format!("Fri, {day} {month} {year} {hour:02}:{minute:02}:{second:02} GMT")
}

pub struct World {
    pub home: Folder,
    pub clock: ManualClock,
    pub server: Server,
    pub asking: Asking,
    pub store: MemoryStore,
    pub is_online: bool,
    /// Where Claude Code has its login, if not in a file, and whether anybody may look there.
    pub keychain: Option<MemoryKeychain>,
    pub may_look: bool,
    /// How much later the clock here is than the server's.
    pub ahead: i64,
    /// Where Pacer keeps its own tokens, where it keeps any.
    pub vault: Option<MemoryVault>,
    /// Where Claude Desktop's key is, where it may be read, and since when.
    pub desktop: Option<MemoryKeychain>,
    pub desktop_since: Option<UtcMs>,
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
            store: MemoryStore::with_id(WriterId::new("w1")),
            is_online: true,
            keychain: None,
            may_look: true,
            ahead: 0,
            vault: None,
            desktop: None,
            desktop_since: None,
            facts: vec![],
            says: vec![],
        }
    }

    /// As on a Mac.
    pub fn with_keychain() -> Self {
        let world = Self::new();
        let file = world.home.file("keychain-db", "");
        Self {
            keychain: Some(MemoryKeychain::new(file)),
            ..world
        }
    }

    pub fn asking(home: &Folder) -> Asking {
        let places = Places {
            home: home.path().to_owned(),
            apps: Some(home.path().join("Library/Application Support")),
            ..Places::default()
        };
        let kept = home.path().join("data/asked.json");
        let mut asking = Asking::new(places, None, WriterId::new("w1"), kept);
        asking.files.placed = |_| None;
        asking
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
        self.has(Some(&text));
    }

    pub fn sign_out(&self) {
        self.has(None);
    }

    /// What Claude Code has for a login from now on.
    pub fn has(&self, text: Option<&str>) {
        let file = ".claude/.credentials.json";
        match (&self.keychain, text) {
            (Some(keychain), text) => {
                keychain.has(text.map(|text| (SERVICE, text, self.now())));
                self.touch_keychain();
            }
            (None, Some(text)) => self.put(file, text),
            (None, None) => drop(fs::remove_file(self.home.path().join(file))),
        }
    }

    /// As a daemon is: with tokens of its own.
    pub fn with_vault() -> Self {
        Self {
            vault: Some(MemoryVault::default()),
            ..Self::new()
        }
    }

    /// Something in it is another, and need not be Claude Code's.
    pub fn touch_keychain(&self) {
        if let Some(keychain) = &self.keychain {
            self.touch(keychain.file());
        }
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
            keychain: match &self.keychain {
                Some(keychain) if self.may_look => Some(keychain),
                _ => None,
            },
            links: &|| self.store.account_links().unwrap().value,
            vault: self.vault.as_ref().map(|vault| vault as &dyn Vault),
            desktop: self.desktop.as_ref().map(|keychain| DesktopKey {
                keychain,
                since: self.desktop_since,
            }),
        };
        *self.server.now.lock().unwrap() = Some(UtcMs(self.clock.now().0 - self.ahead));
        let round = self.asking.round(&around);
        self.catch_up(&round.facts);
        self.facts.extend(round.facts.iter().cloned());
        self.says.extend(round.says);
        round.facts
    }

    /// As the daemon does, with what came in.
    pub fn catch_up(&self, facts: &[Fact]) {
        let mut ledger = self.store.writer(WriterRole::Daemon).unwrap();
        let rules = FlatRules::default();
        ledger.clock_says(self.now(), &rules).unwrap();
        if !facts.is_empty() {
            let facts = facts.to_vec();
            let batch = Batch {
                facts,
                ..Batch::default()
            };
            ledger.apply(batch, &rules).unwrap();
        }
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
            link.account
                .as_ref()
                .map_or("", AccountId::as_str)
                .to_owned(),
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

/// Of nothing but a time.
pub fn request(at: UtcMs) -> Request {
    Request {
        provider: crate::provider(),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new("transcript"),
        reader: 1,
        at,
        id: RequestId::new("r", None),
        session: None,
        other_sessions: vec![],
        turn: None,
        model: None,
        folder: None,
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens::default(),
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    }
}
