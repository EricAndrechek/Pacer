//! Those who came through a door and have not shown yet that they may be there. Any program
//! of this computer can open connections and say nothing. They may wait while there is
//! room, but never keep out somebody who has the token: for one more, the one who waits
//! longest goes.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::http::Line;

/// Ends the listening to a connection, from any thread. Until it is dropped the other side
/// does not see that the connection was closed.
pub type Hush = Box<dyn Fn() + Send>;

#[derive(Default)]
pub struct Hall(Mutex<Waiting>);

#[derive(Default)]
struct Waiting {
    next: u64,
    by_age: BTreeMap<u64, (Arc<AtomicBool>, Hush)>,
}

impl Hall {
    /// A thread that panicked with it has left nothing half done.
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `line`, for as long as nobody else needs its place.
    pub fn receive(self: &Arc<Self>, line: Box<dyn Line>, hush: Hush) -> Guest {
        let must_go = Arc::default();
        let mut waiting = self.waiting();
        let number = waiting.next;
        waiting.next += 1;
        let entry = (Arc::clone(&must_go), hush);
        waiting.by_age.insert(number, entry);
        Guest {
            line,
            must_go,
            place: Place {
                hall: Arc::clone(self),
                number,
            },
        }
    }

    /// Has the one who waits longest go. `false` when nobody is here.
    pub fn make_room(&self) -> bool {
        let first = self.waiting().by_age.pop_first();
        if let Some((_, (must_go, hush))) = &first {
            must_go.store(true, Ordering::Relaxed);
            hush();
        }
        first.is_some()
    }
}

/// A connection that is in the hall, until it is told to [`Line::settle`].
pub struct Guest {
    line: Box<dyn Line>,
    must_go: Arc<AtomicBool>,
    place: Place,
}

struct Place {
    hall: Arc<Hall>,
    number: u64,
}

impl Place {
    fn leave(&self) {
        self.hall.waiting().by_age.remove(&self.number);
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Read for Guest {
    fn read(&mut self, piece: &mut [u8]) -> io::Result<usize> {
        match self.line.read(piece) {
            // Not that they went away: they are still there, and can be told.
            Ok(0) if self.must_go.load(Ordering::Relaxed) => Err(io::ErrorKind::TimedOut.into()),
            read => read,
        }
    }
}

impl Write for Guest {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        self.line.write(piece)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.line.flush()
    }
}

impl Line for Guest {
    fn patience(&self, time: Duration) -> io::Result<()> {
        self.line.patience(time)
    }

    fn settle(&mut self) {
        self.place.leave();
    }

    fn keep(&mut self) -> Option<Box<dyn Line>> {
        self.line.keep()
    }

    // Without it, a command run for the small program could not hear that it went away
    // (`commands.rs`): every guest would be there for ever.
    fn is_gone(&mut self) -> bool {
        self.line.is_gone()
    }

    #[cfg(unix)]
    fn socket(&self) -> Option<&std::os::unix::net::UnixStream> {
        self.line.socket()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guest says what the connection that it is says, of everything that the line can be
    /// asked: one that it did not pass on would be answered by the default for every guest.
    #[cfg(unix)]
    #[test]
    fn a_guest_whose_other_end_was_closed_is_gone() {
        use std::os::unix::net::UnixStream;
        let (here, there) = UnixStream::pair().unwrap();
        let hall = Arc::new(Hall::default());
        let mut guest = hall.receive(Box::new(here), Box::new(|| {}));
        assert!(!guest.is_gone());
        assert!(guest.socket().is_some());
        drop(there);
        assert!(guest.is_gone());
    }
}
