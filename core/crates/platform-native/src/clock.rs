use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pacer_domain::UtcMs;
use pacer_ports::Clock;

/// The computer's own clock.
pub struct SystemClock;

#[allow(clippy::disallowed_methods)] // this is what everyone else uses instead
impl Clock for SystemClock {
    fn now(&self) -> UtcMs {
        // Before 1970 only a clock that was never set is.
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        let since = since.unwrap_or_default().as_millis();
        UtcMs(i64::try_from(since).unwrap_or(i64::MAX))
    }

    fn sleep(&self, time: Duration) {
        thread::sleep(time);
    }
}
