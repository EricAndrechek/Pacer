//! What becomes of the daemon when one part of it goes wrong.

use std::{panic, process, thread};

use pacer_daemon::GUEST;

/// As when the main thread panics.
const PANICKED: i32 = 101;

/// A part that falls over would be missing until the next start, with all else looking well: no
/// limits, no prices, no version without the mistake. So from now on it ends all of it, for the
/// service to start it again. Every part is a thread with a name; those that only read something
/// for another have none, and that one notices. What goes wrong with one connection concerns
/// whoever asked, who must not be able to end the daemon. The main thread ends it by itself.
///
/// Behind the hook that tells of it, which is called first.
pub fn end_with_each() {
    let tell = panic::take_hook();
    panic::set_hook(Box::new(move |panicked| {
        tell(panicked);
        let thread = thread::current();
        if !matches!(thread.name(), None | Some("main" | GUEST)) {
            process::exit(PANICKED);
        }
    }));
}
