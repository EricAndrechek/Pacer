//! The logins that this computer was on before, for what a session says that is still on one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use pacer_domain::{AccountId, UtcMs};
use pacer_ports::Clock;

/// When this computer left each login that it was on before and is not on now.
pub type LoginsLeft = BTreeMap<AccountId, UtcMs>;

/// What is known of them is as old as this at most: all that hangs on it takes minutes.
const GOOD_FOR_MS: i64 = 60_000;

/// Asks for them, and not for each message: that reads every link to an account there is.
pub struct Left {
    clock: Arc<dyn Clock>,
    ask: Box<dyn Fn(UtcMs) -> LoginsLeft + Send + Sync>,
    known: Mutex<Option<(UtcMs, LoginsLeft)>>,
}

impl Left {
    pub fn new(
        clock: Arc<dyn Clock>,
        ask: impl Fn(UtcMs) -> LoginsLeft + Send + Sync + 'static,
    ) -> Self {
        Self {
            clock,
            ask: Box::new(ask),
            known: Mutex::new(None),
        }
    }

    /// When the computer left the login of `account`, if it did. `is_fresh`: as it is now.
    pub fn when(&self, account: &AccountId, is_fresh: bool) -> Option<UtcMs> {
        let now = self.clock.now();
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        let is_good = |at: UtcMs| !is_fresh && (0..GOOD_FOR_MS).contains(&(now.0 - at.0));
        let known = match known.take().filter(|(at, _)| is_good(*at)) {
            Some(good) => known.insert(good),
            None => known.insert((now, (self.ask)(now))),
        };
        known.1.get(account).copied()
    }
}
