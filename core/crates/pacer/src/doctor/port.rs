//! The API's port, where somebody turned it on. Which address it has is not said: that can be
//! the name of a computer.

use pacer_domain::settings::SettingName;

use super::Check;
use crate::config::port::{EXPOSED, port, wanted};
use crate::open::Pacer;

const ABOUT: &str = "port";

/// Nothing where nobody wants one.
pub fn look(pacer: &Pacer, checks: &mut Vec<Check>) {
    let setting = pacer.answers(|answers| answers.one_setting(&SettingName::ApiPort));
    // That the store cannot be read was said of the store.
    let value = setting.ok().and_then(|it| it.setting.value);
    let Some(wanted) = wanted(value.as_ref()) else {
        return;
    };
    let port = port(pacer, value.as_ref());
    checks.push(match port.trouble {
        Some(trouble) if pacer_client::any_daemon(&pacer.data).is_some() => Check::todo(
            ABOUT,
            format!(
                "{trouble} It is looked at again every few seconds. `pacer config --help` has how \
                 to set another port, address or token."
            ),
        ),
        // What to do about the daemon is said there.
        Some(trouble) => Check::note(ABOUT, trouble),
        None if port.asks_for_token => Check::ok(
            ABOUT,
            "The API answers there too, programs that have the token.",
        ),
        None if !wanted.is_for_this_computer() => {
            Check::note(ABOUT, format!("The API answers there too. {EXPOSED}"))
                .run("pacer config token make")
        }
        None => Check::ok(
            ABOUT,
            "The API answers there too, every program on this computer.",
        ),
    });
}
