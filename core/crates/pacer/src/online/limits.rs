//! The daemon's part in asking for limits: what it is asked with, and where the answer goes.

use std::cell::Cell;
use std::sync::Arc;

use pacer_api::{Moment, Trouble, Why};
use pacer_daemon::{Errand, Hub, LimitsOnline};
use pacer_domain::{Fact, UtcMs};
use pacer_platform_native::keychain::LoginKeychain;
use pacer_ports::{Filter, Keychain, SessionQuery, Store, Views, Web};
use pacer_source_claude::{Around, Asking, Hindrance, Outcome};

use super::Thing;

/// For so long an answer of the store to when somebody worked last is good enough. It is
/// about a quarter of an hour.
const FRESH_MS: i64 = 30 * 1000;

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
        last_use: Cell::new(None),
        left: vec![],
    };
    Box::new(move |hub| limits.turn(hub))
}

struct Limits {
    store: Arc<dyn Store>,
    asking: Asking,
    web: Option<Box<dyn Web>>,
    keychain: Option<LoginKeychain>,
    /// When it was asked, and the answer.
    last_use: Cell<Option<(UtcMs, Option<UtcMs>)>>,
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
            last_use: &|| last_use(self.store.as_ref(), &self.last_use, hub.clock().now()),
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

fn last_use(
    store: &dyn Views,
    known: &Cell<Option<(UtcMs, Option<UtcMs>)>>,
    now: UtcMs,
) -> Option<UtcMs> {
    if let Some((at, last)) = known.get()
        && (0..FRESH_MS).contains(&(now.0 - at.0))
    {
        return last;
    }
    let sessions = store.sessions(&SessionQuery {
        filter: Filter::default(),
        span: None,
        limit: 1,
        after: None,
    });
    let sessions = sessions.map_or_else(|_| vec![], |answer| answer.value);
    let last = sessions.first().map(|session| session.last);
    known.set(Some((now, last)));
    last
}
