//! The daemon's part in asking for limits: what it is asked with, and where the answer goes.

use std::sync::Arc;

use pacer_api::{Moment, Trouble, Why};
use pacer_daemon::{Errand, Hub, LimitsOnline};
use pacer_domain::Fact;
use pacer_platform_native::keychain::LoginKeychain;
use pacer_ports::{Keychain, Programs, Store, Vault, Web};
use pacer_source_claude::{Around, Asking, DesktopKey, Hindrance, Outcome, Round};

use super::Thing;
use super::desk::{Change, Shared};

/// What the errand asks with.
pub struct Asks {
    pub web: Option<Box<dyn Web>>,
    /// Claude Code's item.
    pub keychain: Option<LoginKeychain>,
    /// Claude Desktop's key, which the person is asked for.
    pub desktop: Option<LoginKeychain>,
    pub vault: Option<Box<dyn Vault>>,
    /// To ask claude-swap when the logins that it parked end.
    pub programs: Option<Box<dyn Programs>>,
}

pub fn errand(store: Arc<dyn Store>, asking: Asking, asks: Asks, desk: Arc<Shared>) -> Errand {
    let mut limits = Limits {
        store,
        asking,
        asks,
        desk,
        left: vec![],
    };
    Box::new(move |hub| limits.turn(hub))
}

struct Limits {
    store: Arc<dyn Store>,
    asking: Asking,
    asks: Asks,
    desk: Arc<Shared>,
    /// What waits to be taken, when much else does.
    left: Vec<Fact>,
}

impl Limits {
    fn turn(&mut self, hub: &Hub) {
        let now = hub.clock().now();
        let web = self.asks.web.as_deref();
        let web = web.filter(|_| Thing::Limits.is_on(self.store.as_ref()));
        // What somebody added or took away, before anything else.
        let changes = self.desk.changes();
        let done = changes.len();
        let mut changed = Round::default();
        for change in changes {
            match change {
                Change::Add(added) => self.asking.add(added, &mut changed),
                Change::Remove(id) => {
                    let vault = self.asks.vault.as_deref();
                    drop(self.asking.remove(&id, vault, now, &mut changed));
                }
            }
        }
        changed.says.iter().for_each(|sentence| hub.say(sentence));
        self.left.extend(changed.facts);
        if let Err(left) = hub.push(std::mem::take(&mut self.left)) {
            self.left = left;
            self.desk.looked(&self.asking, web.is_some(), now, done);
            return;
        }
        let store = self.store.as_ref();
        let keychain = self.asks.keychain.as_ref();
        let keychain = keychain.filter(|_| Thing::Keychain.is_on(store));
        let desktop = self
            .asks
            .desktop
            .as_ref()
            .filter(|_| Thing::Desktop.is_on(store));
        let desktop = desktop.map(|keychain| DesktopKey {
            keychain: keychain as &dyn Keychain,
            since: Thing::Desktop.since(store),
        });
        // On a Mac claude-swap reads its logins in the keychain to list them: not for somebody
        // who said that Pacer reads no keychain. Elsewhere they are files, which are read here.
        let programs = self.asks.programs.as_deref().filter(|_| keychain.is_some());
        let round = self.asking.round(&Around {
            clock: hub.clock(),
            zone: &hub.zone(),
            web,
            keychain: keychain.map(|keychain| keychain as &dyn Keychain),
            links: &|| {
                let links = self.store.account_links();
                links.map_or_else(|_| vec![], |answer| answer.value)
            },
            vault: self.asks.vault.as_deref(),
            desktop,
            programs,
        });
        round.says.iter().for_each(|sentence| hub.say(sentence));
        self.left = hub.push(round.facts).err().unwrap_or_default();
        self.desk.looked(&self.asking, web.is_some(), now, done);
        // With limits off no login is read, so nothing is said of when one ends.
        let now = hub.clock().now();
        hub.logins_now(web.map(|_| self.asking.login_ends(now)));
        hub.limits_online(match web {
            None => LimitsOnline::Off,
            Some(_) => {
                let logins = self.asking.hindrances(hub.clock().now()).into_iter();
                let logins = logins.map(|(account, it)| (account, it.map(trouble)));
                LimitsOnline::Of(logins.collect())
            }
        });
    }
}

/// In the words of the API.
fn trouble(hindrance: Hindrance) -> Trouble {
    let (why, next) = match hindrance {
        Hindrance::RequestsOnly => (Why::NoLogin, None),
        Hindrance::Ended => (Why::LoginEnded, None),
        Hindrance::Unanswered(outcome, next) => {
            let why = match outcome {
                Outcome::NoNetwork => Why::NoNetwork,
                Outcome::TooOften => Why::TooOften,
                Outcome::SignedOut => Why::SignedOut,
                Outcome::NotUnderstood => Why::NotUnderstood,
                Outcome::Refused | Outcome::Answered => Why::Refused,
            };
            (why, next)
        }
    };
    Trouble {
        why,
        next_try_at: next.map(Moment),
    }
}
