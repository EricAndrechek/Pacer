//! What becomes of the daemon when one part of it goes wrong.

use std::{panic, process, thread};

use pacer_daemon::GUEST;

use crate::foresight::FORECASTS;
use crate::live::LIVE;

/// As when the main thread panics.
const PANICKED: i32 = 101;

/// A part that falls over would be missing until the next start, with all else looking well: no
/// limits, no prices, no version without the mistake. So from now on it ends all of it, for the
/// service to start it again. Every part is a thread with a name; those that only read something
/// for another have none, and that one notices. What goes wrong with one connection concerns
/// whoever asked, who must not be able to end the daemon. So does what goes wrong with the
/// forecasts, which only one question asks for, and with the live estimates, which nobody needs:
/// they catch it themselves, say "failed" or say nothing, and it is told of as a problem, not a
/// crash ([`crate::foresight::catching`]). The main thread ends
/// it by itself.
///
/// Behind the hook that tells of it, which is called first.
pub fn end_with_each() {
    let tell = panic::take_hook();
    panic::set_hook(Box::new(move |panicked| {
        tell(panicked);
        if ends_all(thread::current().name()) {
            process::exit(PANICKED);
        }
    }));
}

/// Whether a panic in the thread of that name ends the daemon.
fn ends_all(name: Option<&str>) -> bool {
    !matches!(name, None | Some("main" | GUEST | FORECASTS | LIVE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_wrong_with_a_question_or_a_forecast_ends_nothing() {
        for name in [None, Some("main"), Some(GUEST), Some(FORECASTS), Some(LIVE)] {
            assert!(!ends_all(name), "{name:?}");
        }
        for name in ["errands", "intake", "widgets", "alerts"] {
            assert!(ends_all(Some(name)), "{name}");
        }
    }
}
