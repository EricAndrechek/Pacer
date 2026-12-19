//! Whether Pacer tells whoever is at this computer that a limit fills. Only here is the system
//! asked whether it may: a question that comes up by itself is one that people say no to.

use pacer_domain::settings::SettingName;
use pacer_platform_native::SystemNotifier;
use pacer_ports::{Notifier, Permission, PlatformError};

use crate::open::Pacer;
use crate::{Failure, print};

/// What became of it, for the person to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub text: String,
    pub is_all: bool,
}

const ASKS: &str = "\nmacOS asks now whether Pacer may show you alerts.\n";
const ON: &str = "Alerts are on. `pacer config` has what Pacer tells you of, and\n\
                  `pacer setup --no-alerts` turns them off.";
const OFF: &str = "Alerts are off.";
const REFUSED: &str = "Alerts are on, and the system shows none of them. Allow Pacer in System\n\
                       Settings, under Notifications.";
const NOBODY_SAID: &str = "Alerts are on, and nobody has told macOS whether Pacer may show them. It\n\
                           shows none until then: `pacer setup --alerts` asks again.";

/// Turns them on or off. What does not work is told, and keeps setup from nothing else.
pub fn turn(on: bool) -> Told {
    let set = |on: bool| Pacer::for_usage()?.set(&SettingName::AlertsOn, Some(&on.into()));
    let done = match on {
        true => turn_on(&SystemNotifier::default(), || set(true)),
        false => set(false).map(|()| told(OFF, true)),
    };
    done.unwrap_or_else(|failure| told(&failure.message, false))
}

fn turn_on(
    notifier: &dyn Notifier,
    set: impl FnOnce() -> Result<(), Failure>,
) -> Result<Told, Failure> {
    let mut may = notifier.permission();
    if may == Ok(Permission::NotAsked) {
        print(ASKS)?;
        may = notifier.ask();
    }
    if let Err(PlatformError::Unavailable(why)) = may {
        let text = format!("Alerts were not turned on, as nothing here could show them:\n{why}.");
        return Ok(told(&text, false));
    }
    // Also after a no: once the system allows it there is nothing more to do.
    set()?;
    Ok(match may {
        Ok(Permission::Granted) => told(ON, true),
        Ok(Permission::Denied) | Err(PlatformError::Denied) => told(REFUSED, false),
        Ok(Permission::NotAsked) => told(NOBODY_SAID, false),
        Err(error) => {
            let text = format!("Alerts are on. Whether they are shown is not known: {error}.");
            told(&text, false)
        }
    })
}

fn told(text: &str, is_all: bool) -> Told {
    Told {
        text: format!("\n{text}\n"),
        is_all,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use pacer_ports::{Notice, OnPressed};

    use super::*;

    /// Says the first until it is asked, and then the second.
    struct Person(
        Result<Permission, PlatformError>,
        Result<Permission, PlatformError>,
    );

    impl Notifier for Person {
        fn permission(&self) -> Result<Permission, PlatformError> {
            self.0.clone()
        }

        fn ask(&self) -> Result<Permission, PlatformError> {
            assert_eq!(self.0, Ok(Permission::NotAsked), "only the first time");
            self.1.clone()
        }

        fn post(&self, _: &Notice) -> Result<(), PlatformError> {
            panic!("there is nothing to say yet")
        }

        fn withdraw(&self, _: &str) -> Result<(), PlatformError> {
            Ok(())
        }

        fn listen(&self, _: OnPressed) {}
    }

    /// Whether they are on afterwards, whether that was all, and how the words begin.
    fn after(person: &Person) -> (bool, bool, String) {
        let is_on = Cell::new(false);
        let told = turn_on(person, || {
            is_on.set(true);
            Ok(())
        });
        let told = told.unwrap();
        let sentence = told.text.trim().replace('\n', " ");
        let sentence = sentence.split_once(". ").map_or("", |it| it.0).to_owned();
        assert!(told.text.lines().all(|line| line.len() <= 80), "{sentence}");
        (is_on.get(), told.is_all, sentence)
    }

    #[test]
    fn the_system_is_asked_once_and_what_it_says_is_told() {
        use Permission::{Denied, Granted, NotAsked};

        let on = |is_all: bool, text: &str| (true, is_all, text.to_owned());
        let never = Err(PlatformError::TooSlow);
        let granted = on(true, "Alerts are on");
        assert_eq!(after(&Person(Ok(Granted), never.clone())), granted);
        assert_eq!(after(&Person(Ok(NotAsked), Ok(Granted))), granted);
        let refused = on(false, "Alerts are on, and the system shows none of them");
        assert_eq!(after(&Person(Ok(Denied), never.clone())), refused);
        assert_eq!(after(&Person(Ok(NotAsked), Ok(Denied))), refused);
        let nobody = "Alerts are on, and nobody has told macOS whether Pacer may show them";
        assert_eq!(
            after(&Person(Ok(NotAsked), Ok(NotAsked))),
            on(false, nobody)
        );
        assert_eq!(
            after(&Person(never.clone(), never)),
            on(false, "Alerts are on")
        );
    }

    #[test]
    fn where_nothing_can_show_them_they_stay_off() {
        let nowhere = Err(PlatformError::Unavailable("there is no screen"));
        let told = turn_on(&Person(nowhere.clone(), nowhere), || {
            panic!("it is not set")
        });
        assert_eq!(
            told.unwrap().text,
            "\nAlerts were not turned on, as nothing here could show them:\nthere is no screen.\n"
        );
    }
}
