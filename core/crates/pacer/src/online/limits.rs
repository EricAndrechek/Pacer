//! The daemon's part in asking for limits: what it is asked with, and where the answer goes.

use std::sync::Arc;

use pacer_api::{Moment, Trouble, Why};
use pacer_daemon::{Errand, Hub, LimitsOnline};
use pacer_domain::Fact;
use pacer_platform_native::keychain::LoginKeychain;
use pacer_ports::{Keychain, Store, Web};
use pacer_source_claude::{Around, Asking, Hindrance, Outcome};

use super::Thing;

pub fn errand(
    store: Arc<dyn Store>,
    asking: Asking,
    web: Option<Box<dyn Web>>,
    keychain: Option<LoginKeychain>,
) -> Errand {
    let mut limits = Limits {
        store,
        asking,
        web,
        keychain,
        left: vec![],
    };
    Box::new(move |hub| limits.turn(hub))
}

struct Limits {
    store: Arc<dyn Store>,
    asking: Asking,
    web: Option<Box<dyn Web>>,
    keychain: Option<LoginKeychain>,
    /// What waits to be taken, when much else does.
    left: Vec<Fact>,
}

impl Limits {
    fn turn(&mut self, hub: &Hub) {
        if let Err(left) = hub.push(std::mem::take(&mut self.left)) {
            self.left = left;
            return;
        }
        let web = self.web.as_deref();
        let web = web.filter(|_| Thing::Limits.is_on(self.store.as_ref()));
        let keychain = self.keychain.as_ref();
        let keychain = keychain.filter(|_| Thing::Keychain.is_on(self.store.as_ref()));
        let round = self.asking.round(&Around {
            clock: hub.clock(),
            zone: &hub.zone(),
            web,
            keychain: keychain.map(|keychain| keychain as &dyn Keychain),
            links: &|| {
                let links = self.store.account_links();
                links.map_or_else(|_| vec![], |answer| answer.value)
            },
        });
        round.says.iter().for_each(|sentence| hub.say(sentence));
        self.left = hub.push(round.facts).err().unwrap_or_default();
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
