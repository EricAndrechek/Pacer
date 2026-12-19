//! The time, for everything this program does. The system's, but for tests of the whole
//! program: they cannot wait for hours, and say what time it is in a file.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use pacer_domain::UtcMs;
use pacer_platform_native::SystemClock;
use pacer_ports::Clock;

/// Names the file. For tests only: nothing that Pacer keeps is right by such a clock. So a
/// program that people get does not know of it.
const GIVEN: &str = "PACER_TEST_CLOCK";

pub fn clock() -> Arc<dyn Clock> {
    let is_for_tests = cfg!(any(debug_assertions, pacer_trial));
    match std::env::var_os(GIVEN).filter(|path| !path.is_empty()) {
        Some(path) if is_for_tests => Arc::new(Given(path.into())),
        _ => Arc::new(SystemClock),
    }
}

/// The milliseconds in a file. Who sleeps asks in a file beside it for a later time, and
/// whoever gives the time may change something before it comes.
struct Given(PathBuf);

impl Clock for Given {
    fn now(&self) -> UtcMs {
        let text = fs::read_to_string(&self.0).unwrap_or_default();
        UtcMs(text.trim().parse().unwrap_or_default())
    }

    fn sleep(&self, time: Duration) {
        let until = self.now().0 + i64::try_from(time.as_millis()).unwrap_or(i64::MAX);
        // Written beside it first, so that nobody reads half a number.
        let (asked, written) = (self.0.with_extension("asked"), self.0.with_extension("new"));
        let _ = fs::write(&written, until.to_string());
        let _ = fs::rename(written, asked);
        while self.now().0 < until {
            SystemClock.sleep(Duration::from_micros(300));
        }
    }
}
