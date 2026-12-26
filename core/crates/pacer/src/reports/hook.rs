//! What happens when this program goes wrong in a way that nobody thought of.

use std::backtrace::Backtrace;
use std::panic::{self, PanicHookInfo};
use std::thread;

use pacer_platform_native::SystemClock;
use pacer_ports::Clock;
use pacer_reports::crash::{Crash, Place, stack};
use pacer_reports::notes::Note;
use pacer_reports::problem::{ForecastStep, Problem};
use pacer_reports::words::{Thread, Wrong};

use super::{Run, note, problem, version};
use crate::foresight::{Catching, catching};

/// From now on. Whoever sits at the terminal still sees what they saw before.
pub fn watch(run: &'static Run) {
    let usual = panic::take_hook();
    panic::set_hook(Box::new(move |panicked| {
        usual(panicked);
        crashed(run, panicked);
    }));
}

/// Nothing in here may go wrong, or the program ends at once, with nobody told.
fn crashed(run: &Run, panicked: &PanicHookInfo) {
    let Some(version) = version() else {
        return;
    };
    let thread = thread::current();
    let place = panicked.location();
    let place = place.and_then(|place| Place::of(place.file(), place.line()));
    // A command that the daemon runs for the small program: the daemon answers that it went
    // wrong, and the small program runs it by itself, which tells of it as its own if it goes
    // wrong there too (`daemon/src/commands.rs`). Told here, it would be told twice, and as an
    // end of the daemon, which goes on.
    if crate::gate::runs_for_another() {
        return;
    }
    // Caught where it went wrong: whoever asked hears that the forecast failed.
    if let Some(doing) = catching() {
        let step = match doing {
            Catching::Ask => ForecastStep::Ask,
            Catching::Work => ForecastStep::Work,
        };
        problem(Problem::forecast(step, place));
        return;
    }
    note(&Note::Crash(Crash {
        at: SystemClock.now(),
        version,
        command: run.command,
        thread: Thread::of(thread.name().unwrap_or_default()),
        // Anything can be in the rest of it.
        wrong: Wrong::read(panicked.payload_as_str().unwrap_or_default()),
        place,
        stack: stack(&Backtrace::force_capture().to_string()),
        after: run.clock.time().as_secs(),
    }));
}
