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
/// The same for a daemon, which says the time in the file and sleeps as long as it is told.
const GIVEN_DAEMON: &str = "PACER_TEST_DAEMON_CLOCK";

pub fn clock() -> Arc<dyn Clock> {
    of_command(std::env::var_os(GIVEN).as_deref()).0
}

/// The clock of a command that was started with `given` in its `PACER_TEST_CLOCK`, as
/// [`clock`] would be in its own process, and whether a test gives the time: for a command
/// that a daemon runs for the small program that handed it on.
pub fn of_command(given: Option<&std::ffi::OsStr>) -> (Arc<dyn Clock>, bool) {
    let is_for_tests = cfg!(any(debug_assertions, pacer_trial));
    let path = given.filter(|path| !path.is_empty() && is_for_tests);
    match path {
        Some(path) => (Arc::new(Given(path.into())), true),
        None => (Arc::new(SystemClock), false),
    }
}

/// The daemon's. Where a test gives it the time it sleeps by the system's all the same: it
/// waits for much that no test knows of, and only what it answers is to be about that time.
pub fn of_daemon() -> Arc<dyn Clock> {
    let is_for_tests = cfg!(any(debug_assertions, pacer_trial));
    let path = std::env::var_os(GIVEN_DAEMON).filter(|path| !path.is_empty());
    match path.filter(|_| is_for_tests) {
        Some(path) => Arc::new(Told(Given(path.into()))),
        None => Arc::new(SystemClock),
    }
}

/// Whether a test gives the time. What it then waits for comes at the moment the test says,
/// and nothing may move that by a share of this process's own.
pub fn is_given() -> bool {
    of_command(std::env::var_os(GIVEN).as_deref()).1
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

/// The time in a file, for who sleeps by the system's clock.
struct Told(Given);

impl Clock for Told {
    fn now(&self) -> UtcMs {
        self.0.now()
    }

    fn sleep(&self, time: Duration) {
        SystemClock.sleep(time);
    }
}
