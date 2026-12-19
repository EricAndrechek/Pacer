//! The API's port, as the setting `api.port` has it: opened, closed and opened elsewhere while
//! everything else goes on.
//!
//! On a thread that sleeps until something was set. A port that another program has, or an
//! address that this computer does not have yet, is tried again now and then: the program can
//! end, and the network can come.

use std::sync::Arc;
use std::time::Duration;
use std::{io, thread};

use pacer_api::Changed;
use pacer_domain::UtcMs;
use pacer_domain::settings::{ApiPort, SettingName, SettingValue};
use pacer_engine::holds;
use pacer_ports::Revision;

use crate::door::Door;
use crate::hub::Hub;
use crate::server::{Server, Standing};

/// Until the setting is read again though nobody said that it changed: a command writes it
/// itself when the daemon is too slow to answer. It is one row of the store.
const EVERY: Duration = Duration::from_secs(60);

/// Keeps the port as it is set, until [`Hub::stop`]. One that cannot be had is tried again
/// after `again`.
pub fn keep_port(hub: &Arc<Hub>, again: Duration) -> io::Result<()> {
    let keeper = Keeper {
        hub: Arc::clone(hub),
        again,
        open: None,
        said: None,
        is_in_trouble: false,
    };
    let thread = thread::Builder::new().name("port".to_owned());
    thread.spawn(move || keeper.keep())?;
    Ok(())
}

struct Keeper {
    hub: Arc<Hub>,
    again: Duration,
    /// Where it answers, and whoever stands there.
    open: Option<(String, Standing)>,
    /// What was last said to be wrong, and of which address: each is said once.
    said: Option<(String, String)>,
    is_in_trouble: bool,
}

impl Keeper {
    fn keep(mut self) {
        let hub = Arc::clone(&self.hub);
        let mut looked = None;
        let mut seen = None;
        while !hub.bell.is_stopping() {
            let news = hub.news(); // before looking: what comes while it looks is for the next
            let now = hub.clock().now();
            let changes = hub.changes_since(seen);
            let of = Revision(changes.revision);
            let is_due = looked.is_none_or(|last| self.time_left(last, now).is_zero());
            if is_due || changes.topics.contains(&Changed::Settings) {
                looked = Some(now);
                // What could not be read is for the next time, and that is soon.
                self.is_in_trouble |= self.look(of).is_none();
            }
            seen = Some(of);
            let left = self.time_left(looked.unwrap_or(now), hub.clock().now());
            hub.wait_while(left, |now| now.news == news);
        }
    }

    /// Until the next look, after the one at `last`. A clock that was put back leaves none.
    fn time_left(&self, last: UtcMs, now: UtcMs) -> Duration {
        let apart = match self.is_in_trouble {
            true => self.again,
            false => EVERY,
        };
        match u64::try_from(now.0 - last.0) {
            Ok(passed) => apart.saturating_sub(Duration::from_millis(passed)),
            Err(_) => Duration::ZERO,
        }
    }

    /// `of`: the store as it is at least.
    fn look(&mut self, of: Revision) -> Option<()> {
        let name = SettingName::ApiPort;
        let said = self.hub.ask(|answers| Ok(holds(answers.store, &name)?));
        let said = said.ok()?;
        let wanted = said.and_then(|said| ApiPort::read(&said).ok());
        let wanted = wanted.filter(|wanted| wanted.on);
        let at = wanted.as_ref().map(ApiPort::url);
        if self.open.as_ref().map(|(url, _)| url) != at.as_ref()
            && let Some((url, standing)) = self.open.take()
        {
            standing.close();
            // Who listens there is to go now, not when the next one is open.
            self.hub.port_is(None, None, None);
            self.hub.say(&format!("No longer answering at {url}."));
        }
        let trouble = match &wanted {
            Some(wanted) if self.open.is_none() => self.open(wanted).err(),
            _ => None,
        };
        self.is_in_trouble = trouble.is_some();
        // One that is there and lets nobody in is said here too, and shown by [`Hub::port`].
        let wrong = trouble.clone().or_else(|| self.hub.token().read().err());
        self.say_once(at.clone(), wrong);
        self.hub
            .port_is(at.filter(|_| self.open.is_some()), trouble, Some(of));
        Some(())
    }

    fn open(&mut self, wanted: &ApiPort) -> Result<(), String> {
        let door = Door::port(wanted, self.hub.token().clone())?;
        let standing = Server::new(&self.hub).answer_at(door);
        let no_thread = |_| "The API has no port, as a thread cannot be started.".to_owned();
        let standing = standing.map_err(no_thread)?;
        let url = wanted.url();
        self.hub.say(&format!("Answering at {url}."));
        self.open = Some((url, standing));
        Ok(())
    }

    fn say_once(&mut self, at: Option<String>, wrong: Option<String>) {
        let now = at.zip(wrong);
        if let Some((_, why)) = &now
            && self.said != now
        {
            self.hub
                .say(&format!("{why} The socket answers all the same."));
        }
        self.said = now;
    }
}
