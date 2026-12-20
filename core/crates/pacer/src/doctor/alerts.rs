//! Whether what Pacer says by itself can be seen.

use pacer_domain::settings::SettingName;
use pacer_engine::holds;
use pacer_platform_native::services;

use super::Check;
use crate::open::Pacer;
use crate::setup::{Here, is_in_app};

const ABOUT: &str = "alerts";

pub fn look(here: &Here, pacer: Option<&Pacer>, checks: &mut Vec<Check>) {
    let Some(pacer) = pacer else {
        return;
    };
    let holds = holds(pacer.store.as_ref(), &SettingName::AlertsOn);
    if holds.is_ok_and(|on| on == Some(true.into())) {
        let daemon = pacer_client::any_daemon(&here.data);
        checks.push(match &daemon {
            Some(about) => on(about.notices.as_deref()),
            None => Check::note(ABOUT, "On. The daemon says them, and it does not run."),
        });
        return;
    }
    // Where nothing can show them they are off for good, and nobody misses them.
    let can_be = match cfg!(target_os = "macos") {
        true => is_in_app(),
        false => services::has_screen(),
    };
    if can_be {
        checks.push(Check::note(ABOUT, "Off. Setup turns them on:").run("pacer setup --alerts"));
    }
}

/// As the daemon found it ([`About::notices`](pacer_api::About::notices)).
fn on(notices: Option<&str>) -> Check {
    match notices {
        Some("refused") => Check::todo(
            ABOUT,
            "On, and macOS shows none of them. Allow Pacer in System Settings, under Notifications.",
        ),
        Some("not_asked") => Check::todo(
            ABOUT,
            "On, and macOS was not asked whether Pacer may show them:",
        )
        .run("pacer setup --alerts"),
        Some("nowhere") => Check::todo(ABOUT, "On, and nothing here can show them. Turn them off:")
            .run("pacer setup --no-alerts"),
        Some("shown") => Check::ok(ABOUT, "On, and this computer shows them."),
        // It has not looked yet, or is of a version that says something else.
        _ => Check::ok(ABOUT, "On."),
    }
}

#[cfg(test)]
mod tests {
    use super::super::State;
    use super::*;

    #[test]
    fn what_keeps_them_from_being_seen_is_something_to_do() {
        for (said, state, runs) in [
            (Some("shown"), State::Ok, 0),
            (None, State::Ok, 0),
            (Some("of a newer version"), State::Ok, 0),
            (Some("refused"), State::Todo, 0),
            (Some("not_asked"), State::Todo, 1),
            (Some("nowhere"), State::Todo, 1),
        ] {
            let check = on(said);
            assert_eq!((check.state, check.run.len()), (state, runs), "{said:?}");
        }
    }
}
