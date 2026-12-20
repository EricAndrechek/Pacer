//! The daemon, which is good to have where a system can keep one running, and not needed.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use pacer_api::{About, SOCKET, source_name};
use pacer_daemon::{fell_over, is_running};
use pacer_platform_native::services::{self, Manager, Service};
use pacer_platform_native::{SystemClock, SystemWatcher};
use pacer_ports::{Clock, Store, Wake, Watcher};
use pacer_store_sqlite::SCHEMA;
use pacer_update::Version;

use super::{Check, State};
use crate::MAKES_NO_SENSE;
use crate::open::{Pacer, VERSION};
use crate::setup::{
    Differs, Here, RESTART, Record, SERVICE, STARTS, WITHIN, has_no_program, is_in_app,
    is_in_windows, is_kept_by_app, log_command, manager, why_it_ended,
};

const ABOUT: &str = "daemon";
/// Before that, where systemd has given up: it would say no.
const FORGET: &str = "systemctl --user reset-failed pacer";

/// The service, and what to type for its log.
struct Seen {
    service: Service,
    log: String,
}

/// So often in one day is no accident.
const OFTEN: usize = 5;

pub fn look(here: &Here, pacer: Option<&Pacer>, record: Option<&Record>, checks: &mut Vec<Check>) {
    let manager = manager();
    let seen = Seen {
        service: match &manager {
            Manager::Here(user) => user.service(SERVICE).unwrap_or_default(),
            _ => Service::default(),
        },
        log: log_command(&here.places),
    };
    let service = &seen.service;
    let (data, claude) = (Differs::data(), Differs::claude());
    let is_elsewhere = data.as_ref().is_some_and(Differs::is_named_here);
    match pacer_client::any_daemon(&here.data) {
        Some(about) => answering(here, pacer, &about, &seen, checks),
        None if is_running(&here.data) => checks.push(restart(
            Check::todo(ABOUT, "It runs and does not answer."),
            &seen,
        )),
        // Started again, it would still not be one for this folder.
        None if is_elsewhere => {}
        None => checks.push(absent(here, record, &manager, &seen)),
    }
    for differs in [data, claude].into_iter().flatten() {
        let shell = differs.for_this_shell();
        let way = match shell {
            Some(_) => " Have this shell go by the service, or the service by this shell:",
            None => "",
        };
        let check = Check::todo(ABOUT, format!("{}{way}", differs.text(here)));
        let commands = shell.into_iter();
        let commands = commands.chain([differs.for_the_service()]);
        checks.push(commands.fold(check, Check::run));
    }
    let times = fell_over(&here.data, SystemClock.now());
    if (service.is_running || is_in_app()) && times >= OFTEN {
        let text = format!("It ended {times} times in the last day, and nobody had asked it to.");
        checks.push(Check::todo(ABOUT, text).run(&seen.log));
    }
    if service.is_loaded && !is_in_app() && is_kept_by_app(&here.data, &manager) {
        let text = "Pacer.app counts in the background already. The service of `pacer setup` is \
                    started again every ten seconds, and ends each time.";
        checks.push(Check::todo(ABOUT, text).run("pacer setup"));
    } else if service.is_loaded && !service.is_enabled {
        checks.push(Check::todo(ABOUT, "It does not start by itself.").run("pacer setup"));
    }
    if service.is_running && !is_in_windows() && !services::has_screen() && !services::lingers() {
        checks.push(Check::note(ABOUT, "It ends when you log out.").run("loginctl enable-linger"));
    }
}

/// The daemon and this program are of different versions. Which one is older says what helps:
/// starting an old program again changes nothing about it.
fn other_version(theirs: &str, seen: &Seen) -> Check {
    let newer = match (theirs.parse::<Version>(), VERSION.parse::<Version>()) {
        (Ok(theirs), Ok(ours)) => theirs > ours,
        _ => false,
    };
    if newer {
        let text = format!(
            "This program is of version {VERSION}, older than the daemon, which is of version \
             {theirs}. Update this program."
        );
        Check::todo(ABOUT, text).run("pacer update")
    } else {
        let text = format!("It is of version {theirs}, and this is {VERSION}.");
        restart(Check::todo(ABOUT, text), seen)
    }
}

/// The limit that is meant, and not another: raising `max_user_watches` does nothing for
/// `max_user_instances`.
fn raise_limit(check: Check, error: &str) -> Check {
    let (name, to) = if error.contains("max_user_instances") {
        ("fs.inotify.max_user_instances", 512)
    } else {
        ("fs.inotify.max_user_watches", 524_288)
    };
    check
        .run(format!(
            "echo {name}={to} | sudo tee /etc/sysctl.d/60-pacer.conf"
        ))
        .run("sudo sysctl --system")
}

fn restart(check: Check, seen: &Seen) -> Check {
    if seen.service.is_loaded {
        check.run(RESTART).run(&seen.log)
    } else {
        check
    }
}

fn absent(here: &Here, record: Option<&Record>, manager: &Manager, seen: &Seen) -> Check {
    let was_set_up = record.is_some_and(|record| record.service);
    match manager {
        Manager::None => Check::ok(
            ABOUT,
            "No background service, and none is needed. Every command reads what is new first.",
        ),
        Manager::NotForThisUser if was_set_up => Check::note(
            ABOUT,
            format!(
                "It starts when you log in: {} has nothing running for you yet.",
                services::NAME
            ),
        ),
        Manager::Here(user) if seen.service.is_loaded => {
            down(seen, why_it_ended(here, user, &seen.service))
        }
        Manager::Here(_) if was_set_up => {
            Check::todo(ABOUT, "Its service is gone. Commands work without it.").run("pacer setup")
        }
        _ if is_in_app() => Check::note(
            ABOUT,
            "It does not run. The app that this program is part of looks after it.",
        ),
        _ => Check::note(
            ABOUT,
            "No background service. Every command reads what is new first. `pacer setup` starts one.",
        ),
    }
}

/// It is there and does not run. `why` is how it ended.
fn down(seen: &Seen, why: Option<String>) -> Check {
    let service = &seen.service;
    let is_final = service.ended_with == Some(i32::from(MAKES_NO_SENSE));
    let how = if service.is_given_up && !is_final {
        format!(
            "It ended more than {STARTS} times within {WITHIN} minutes, so systemd does not start \
             it any more"
        )
    } else if service.is_given_up {
        "It ended and is not started again".to_owned()
    } else {
        "It is not running".to_owned()
    };
    // Where nobody knows more, at least the word for it.
    let why = why.or_else(|| service.trouble.clone());
    let why = why.map_or(String::new(), |why| format!(" ({why})"));
    let check = Check::todo(ABOUT, format!("{how}{why}. Commands work without it."));
    if has_no_program(service) {
        return check.run("pacer setup");
    }
    if service.is_given_up {
        return restart(check.run(FORGET), seen);
    }
    restart(check, seen)
}

fn answering(
    here: &Here,
    pacer: Option<&Pacer>,
    about: &About,
    seen: &Seen,
    checks: &mut Vec<Check>,
) {
    if about.version != VERSION {
        checks.push(other_version(&about.version, seen));
        return;
    }
    // As two trials have it, or a build of one's own.
    if about.store_version.is_some_and(|theirs| theirs != SCHEMA) {
        checks.push(
            Check::todo(
                ABOUT,
                "It is another build of this version, and keeps the store in another form than \
                 this program reads.",
            )
            .run("pacer setup"),
        );
        return;
    }
    let mode = fs::metadata(here.data.join(SOCKET)).map(|found| found.permissions().mode());
    if mode.is_ok_and(|mode| mode & 0o077 != 0) {
        let text = "Others on this computer can ask it.";
        checks.push(restart(Check::todo(ABOUT, text), seen));
    }
    let Some(pacer) = pacer else {
        checks.push(Check::ok(ABOUT, "It answers."));
        return;
    };
    if about.store != pacer.store.id().to_string() {
        let text = "It keeps another store than the one that is there now.";
        checks.push(restart(Check::todo(ABOUT, text), seen));
        return;
    }
    // It takes in the same, and what is in its way was said of the store.
    let is_in_trouble = checks
        .iter()
        .any(|it| it.about == super::store::ABOUT && it.state > State::Note);
    checks.push(reads(pacer, about, is_in_trouble));
}

/// Whether it reads what this shell would read, and hears of what is new.
fn reads(pacer: &Pacer, about: &About, is_in_trouble: bool) -> Check {
    for agent in &pacer.agents {
        for source in &agent.sources {
            let Wake::Changes(folders) = source.wake() else {
                continue;
            };
            let name = source_name(&agent.id, &source.id(), &folders);
            if about.up_to_date.contains(&name) {
                continue;
            }
            let start = name.rsplit_once(' ').map_or("", |(start, _)| start);
            if about.up_to_date.iter().any(|it| it.starts_with(start)) {
                if Differs::claude().is_some() {
                    return Check::ok(ABOUT, "It answers.");
                }
                return Check::todo(
                    ABOUT,
                    "It reads other folders than this shell does: CLAUDE_CONFIG_DIR, \
                     XDG_CONFIG_HOME or HOME is another one. Setup gives it those of the shell it \
                     is run in, and keeps what that one does not have. Set to nothing, it goes.",
                )
                .run(match std::env::var_os("CLAUDE_CONFIG_DIR") {
                    Some(_) => "pacer setup",
                    None => "CLAUDE_CONFIG_DIR= pacer setup",
                });
            }
            return match SystemWatcher.watch(&folders, Box::new(|_| {})) {
                Ok(_) if is_in_trouble => Check::ok(ABOUT, "It answers."),
                Ok(_) => Check::note(ABOUT, "It answers, and is still reading what there is."),
                Err(error) if error.to_string().contains("max_user") => {
                    let text =
                        format!("It answers, and does not hear what is new at once: {error}.");
                    raise_limit(Check::todo(ABOUT, text), &error.to_string())
                }
                Err(error) => Check::note(
                    ABOUT,
                    format!("It answers, and looks for what is new every few minutes: {error}."),
                ),
            };
        }
    }
    Check::ok(ABOUT, "It answers, and has read everything up to now.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::NO_PROGRAM;

    fn seen(service: Service) -> Seen {
        Seen {
            service,
            log: "read the log".to_owned(),
        }
    }

    #[test]
    fn a_daemon_that_is_newer_is_not_helped_by_a_restart_of_it() {
        let check = other_version("99.0.0", &seen(Service::default()));
        assert!(check.text.contains("Update this program"), "{}", check.text);
        assert_eq!(check.run, ["pacer update"]);
        let check = other_version("0.0.1", &seen(Service::default()));
        assert!(check.text.contains("It is of version 0.0.1"));
    }

    #[test]
    fn one_that_systemd_has_given_up_is_said_with_how_to_start_it() {
        let service = Service {
            is_loaded: true,
            is_given_up: true,
            trouble: Some("exit-code".into()),
            ended_with: Some(101),
            ..Service::default()
        };
        let check = down(&seen(service.clone()), Some("a mistake in Pacer".into()));
        assert_eq!(
            check.text,
            "It ended more than 10 times within 10 minutes, so systemd does not start it any more \
             (a mistake in Pacer). Commands work without it."
        );
        assert_eq!(check.run, [FORGET, RESTART, "read the log"]);
        // What makes no sense was tried once.
        let once = Service {
            ended_with: Some(1),
            ..service.clone()
        };
        let check = down(&seen(once), None);
        assert!(
            check
                .text
                .starts_with("It ended and is not started again (exit-code).")
        );
        let gone = Service {
            ended_with: Some(NO_PROGRAM),
            ..service
        };
        assert_eq!(down(&seen(gone), None).run, ["pacer setup"]);
    }

    #[test]
    fn the_limit_that_is_too_low_is_the_one_to_raise() {
        let check = |error: &str| raise_limit(Check::todo(ABOUT, ""), error).run;
        let instances = check("fs.inotify.max_user_instances allows no more programs to watch");
        assert!(instances[0].contains("max_user_instances"), "{instances:?}");
        let watches = check("fs.inotify.max_user_watches allows too few folders");
        assert!(watches[0].contains("max_user_watches"), "{watches:?}");
    }
}
