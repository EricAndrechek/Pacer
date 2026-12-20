//! `org.freedesktop.Notifications`: whatever shows notices on this desktop answers to that
//! name. Where no desktop runs, as on a server, nobody does.

use std::collections::{BTreeMap, HashMap};
use std::future::poll_fn;
use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use futures_core::Stream;
use pacer_ports::{Notice, Notifier, OnPressed, Permission, PlatformError, Pressed};
use serde::Serialize;
use zbus::connection::{Builder, Connection};
use zbus::message::Type;
use zbus::{MatchRule, Message, MessageStream, Variant, block_on, fdo};

use super::MUTE;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Another program answers within milliseconds. One that has to be started first takes longer.
const PATIENCE: Duration = Duration::from_secs(5);

const PRESSED_MUTE: &str = "mute";

const NO_DESKTOP: PlatformError =
    PlatformError::Unavailable("no desktop runs here that shows them");

#[derive(Default)]
pub struct SystemNotifier {
    /// Of the bus, in a test.
    address: Option<String>,
    /// Since something was asked for the first time, until it ends.
    bus: Mutex<Option<Connection>>,
    shown: Arc<Mutex<Shown>>,
    pressed: Mutex<Option<Arc<OnPressed>>>,
}

/// The numbers that the desktop has for our ids, since this program runs.
type Shown = BTreeMap<String, u32>;

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// There is no app to bring up here.
pub fn open_app() {}

impl SystemNotifier {
    fn bus(&self) -> Result<Connection, PlatformError> {
        let mut known = lock(&self.bus);
        if let Some(bus) = known.as_ref().filter(|bus| !bus.is_closed()) {
            return Ok(bus.clone());
        }
        let builder = match &self.address {
            Some(address) => Builder::address(address.as_str()),
            None => Builder::session(),
        };
        // A bus that cannot be reached is none.
        let bus = block_on(builder.method_timeout(PATIENCE).build()).map_err(|_| NO_DESKTOP)?;
        if let Some(pressed) = &*lock(&self.pressed) {
            self.hear(&bus, pressed)?;
        }
        Ok(known.insert(bus).clone())
    }

    /// What the desktop that runs now can do. It may be another one than the last time.
    fn abilities(&self, bus: &Connection) -> Result<Vec<String>, PlatformError> {
        let can = call(bus, "GetCapabilities", &())?;
        can.body().deserialize().map_err(|_| failed(None))
    }

    /// Tells whoever wants to know what is pressed, on a thread of its own until `bus` ends.
    fn hear(&self, bus: &Connection, pressed: &Arc<OnPressed>) -> Result<(), PlatformError> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(NAME)
            .member("ActionInvoked")
            .build()
            .map_err(|_| failed(None))?;
        let signals = MessageStream::for_match_rule(rule, bus, None);
        let mut signals = block_on(signals).map_err(|error| why(&error))?;
        let (pressed, shown) = (Arc::clone(pressed), Arc::clone(&self.shown));
        let thread = thread::Builder::new().name("notices".to_owned());
        let hears = thread.spawn(move || {
            let mut next = || block_on(poll_fn(|cx| Pin::new(&mut signals).poll_next(cx)));
            while let Some(signal) = next() {
                let signal = signal.ok();
                let said = signal.and_then(|it| it.body().deserialize::<(u32, String)>().ok());
                // Everybody hears of everybody's.
                let ours = said.filter(|(_, key)| key == PRESSED_MUTE);
                let id = ours.and_then(|(number, _)| {
                    let shown = lock(&shown);
                    Some(shown.iter().find(|(_, it)| **it == number)?.0.clone())
                });
                if let Some(id) = id {
                    pressed(Pressed::Mute, &id);
                }
            }
        });
        hears.map(drop).map_err(|error| PlatformError::Failed {
            what: "starting a thread",
            code: error.raw_os_error(),
        })
    }
}

fn call<B>(bus: &Connection, method: &str, body: &B) -> Result<Message, PlatformError>
where
    B: Serialize + zbus::DynamicType,
{
    let asked = bus.call_method(Some(NAME), PATH, Some(NAME), method, body);
    block_on(asked).map_err(|error| why(&error))
}

fn why(error: &zbus::Error) -> PlatformError {
    match error {
        zbus::Error::InputOutput(error) if error.kind() == ErrorKind::TimedOut => {
            PlatformError::TooSlow
        }
        zbus::Error::InputOutput(error) => failed(Some(error)),
        zbus::Error::FDO(error) => match &**error {
            // Nobody has the name, or whoever could have it does not start.
            fdo::Error::ServiceUnknown(_)
            | fdo::Error::NameHasNoOwner(_)
            | fdo::Error::SpawnExecFailed(_)
            | fdo::Error::SpawnForkFailed(_)
            | fdo::Error::SpawnChildExited(_)
            | fdo::Error::SpawnChildSignaled(_)
            | fdo::Error::SpawnFailed(_) => NO_DESKTOP,
            fdo::Error::NoReply(_) | fdo::Error::Timeout(_) | fdo::Error::TimedOut(_) => {
                PlatformError::TooSlow
            }
            _ => failed(None),
        },
        _ => failed(None),
    }
}

fn failed(error: Option<&io::Error>) -> PlatformError {
    PlatformError::Failed {
        what: "asking the desktop",
        code: error.and_then(io::Error::raw_os_error),
    }
}

fn plain(text: &str) -> String {
    let text = text.replace('&', "&amp;");
    text.replace('<', "&lt;").replace('>', "&gt;")
}

impl Notifier for SystemNotifier {
    /// A desktop has no word for who may, so there is nobody to ask either.
    fn permission(&self) -> Result<Permission, PlatformError> {
        self.abilities(&self.bus()?)?;
        Ok(Permission::Granted)
    }

    fn ask(&self) -> Result<Permission, PlatformError> {
        self.permission()
    }

    fn post(&self, notice: &Notice) -> Result<(), PlatformError> {
        let bus = self.bus()?;
        let can = self.abilities(&bus)?;
        let replaces = lock(&self.shown).get(&notice.id).copied().unwrap_or(0);
        // Then it reads `<b>` and `&amp;` in a text.
        let body = match can.iter().any(|it| it == "body-markup") {
            true => plain(&notice.body),
            false => notice.body.clone(),
        };
        let buttons: &[&str] = match notice.mute.is_some() {
            true => &[PRESSED_MUTE, MUTE],
            false => &[],
        };
        let urgency: u8 = if notice.is_quiet { 0 } else { 1 };
        let hints = HashMap::from([("urgency", Variant::from(urgency))]);
        // It goes when the desktop thinks that it was seen.
        let usual = -1;
        let asked = (
            "Pacer",
            replaces,
            "",
            &notice.title,
            body,
            buttons,
            hints,
            usual,
        );
        let shown = call(&bus, "Notify", &asked)?;
        let number = shown.body().deserialize().map_err(|_| failed(None))?;
        lock(&self.shown).insert(notice.id.clone(), number);
        Ok(())
    }

    fn withdraw(&self, id: &str) -> Result<(), PlatformError> {
        let Some(number) = lock(&self.shown).remove(id) else {
            return Ok(());
        };
        match call(&self.bus()?, "CloseNotification", &(number,)) {
            // Some say so when it is not there any more.
            Ok(_) | Err(PlatformError::Failed { .. }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn listen(&self, pressed: OnPressed) {
        *lock(&self.pressed) = Some(Arc::new(pressed));
        // On a bus that is there already nobody listens.
        *lock(&self.bus) = None;
    }
}

#[cfg(test)]
mod tests;
