//! Becoming the next version: looks for one now and then, if this program can, and ends
//! once another lies where it was started from, whoever put it there. Its service starts
//! that one. The same where the store lies no more that it has open.
//!
//! On a thread of its own, as a download can take minutes. The end is asked for as when the
//! system does it: what is being stored is finished first.

use std::sync::Arc;
use std::{io, mem, thread};

use crate::errands::{GLANCE, NowAndThen};
use crate::hub::Hub;

pub struct Renew {
    /// Whether another program lies where this one was started from. For as long as it
    /// takes to look, or until a download it is in the middle of ends, an old daemon goes on.
    pub is_replaced: Box<dyn Fn() -> bool + Send>,
    /// Looks for a newer version and puts it there. `None`: this program cannot.
    pub look: Option<NowAndThen>,
    pub store: StoreIsGone,
}

/// Whether the store that the daemon has open was moved, deleted or replaced. It would go on
/// to answer from it for ever, with numbers that everybody else has left behind, and nothing
/// else notices: an open file can be read wherever it went.
pub struct StoreIsGone {
    look: Box<dyn Fn() -> bool + Send>,
    /// What the last look said.
    was_gone: bool,
}

impl StoreIsGone {
    pub fn new(look: impl Fn() -> bool + Send + 'static) -> Self {
        Self {
            look: Box::new(look),
            was_gone: false,
        }
    }

    /// Two looks one after the other have to say it, as somebody may be about to put it back.
    fn for_good(&mut self) -> bool {
        let is_gone = (self.look)();
        mem::replace(&mut self.was_gone, is_gone) && is_gone
    }
}

/// Starts doing so, until [`Hub::stop`], which is also what this calls in the end. Nothing
/// else is done on this thread: whatever goes wrong there, the version without that mistake
/// still comes.
pub fn renew(mut with: Renew, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name("renew".to_owned());
    thread.spawn(move || {
        while with.goes_on(&hub) {
            hub.bell.pause(GLANCE);
        }
    })?;
    Ok(())
}

impl Renew {
    /// One look at whether it is over and whether it is time.
    fn goes_on(&mut self, hub: &Hub) -> bool {
        if hub.bell.is_stopping() {
            return false;
        }
        if (self.is_replaced)() {
            hub.say(
                "Another version of Pacer was put in the place of this one, which ends now. A \
                 service starts the new one; without a service, start it yourself.",
            );
            hub.stop();
            return false;
        }
        if self.store.for_good() {
            hub.say(
                "The store was moved, deleted or replaced while this daemon had it open, so it \
                 ends now. A service starts it again with the store that is there then; without \
                 a service, start it yourself.",
            );
            hub.stop();
            return false;
        }
        if let Some(look) = &mut self.look {
            look.turn(hub);
        }
        true
    }
}

#[cfg(test)]
mod tests;
