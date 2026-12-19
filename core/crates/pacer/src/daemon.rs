//! `pacer daemon`: in the foreground, for systemd, launchd or a terminal to run.

use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use std::{fs, process, thread};

use pacer_api::{About, SOCKET};
use pacer_daemon::{
    Alerting, Door, Follow, GLANCE, Hub, Parts, Server, endpoints, follow, keep_widgets, only_one,
    renew, run_errands, say_alerts, take_telemetry,
};
use pacer_domain::{UtcMs, Zone};
use pacer_platform_native::{
    SystemClock, SystemNotifier, SystemWatcher, background, files, open_app, signals,
};
use pacer_ports::{Clock, Secret, Store};

use crate::args::{DaemonArgs, IN_BACKGROUND};
use crate::open::{Pacer, VERSION, locations, window_names};
use crate::reports::{self, Telling};
use crate::setup::{LOG_FILE, keep_log_short};
use crate::update::{self, Here};
use crate::{Failure, online, parts, usage};

/// Once asked to end, it has this long to finish. What it was taking in then is taken in
/// the next time, as after a power cut.
const ENDING: Duration = Duration::from_millis(700);

/// The zone is asked for anew after this long: a laptop travels.
const ZONE_MS: i64 = 60 * 1000;

pub fn run(asked: &DaemonArgs) -> Result<(), Failure> {
    if asked.in_background {
        go_to_the_background()?;
    }
    parts::end_with_each();
    pacer_platform_native::process::keep_memory_private();
    let token = asked.token_file.as_deref().map(token).transpose()?;
    // Early, or a version that comes meanwhile would be taken for this one.
    let here = Here::find();
    update::after_an_update();
    let places = locations()?;
    keep_log_short(&places.data);
    let socket = places.data.join(SOCKET);
    let answering = end_when_asked(socket.clone(), asked.while_stdin_open)?;
    // Before the store, which may be what there is to tell about.
    let telling = Telling::start(&places, say);
    let Some(pacer) = open_when_it_can_be(here.as_ref().ok()) else {
        return Ok(());
    };
    telling.knows(&pacer);
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let _only = only_one(&pacer.data)
        .map_err(|error| cannot("The data folder cannot be used", &error))?
        .ok_or_else(|| {
            // Not a failure to try again: a service that did would start this every few
            // seconds for as long as the other one runs.
            Failure::misused(format!(
                "A daemon runs already for {}.",
                pacer.data.display()
            ))
        })?;
    let store: Arc<dyn Store> = Arc::clone(&pacer.store) as Arc<dyn Store>;
    let mut about = About::new(VERSION, store.id().to_string(), &endpoints());
    about.store_version = Some(pacer_store_sqlite::SCHEMA);
    about.reports_off_by = reports::off_by_variable().map(Into::into);
    let hub = Hub::new(Parts {
        about,
        store,
        clock,
        zone: zone(),
        names: window_names(),
        say: Box::new(say),
    });

    let _ = answering.set(Arc::clone(&hub));
    let server = Server::new(&hub);
    let door = Door::socket(&socket).map_err(|error| no_socket(&socket, &error))?;
    open(&server, door)?;
    say(&format!("Answering at {}.", socket.display()));
    if let Some(port) = asked.port {
        let door = Door::port(port, token).map_err(|error| {
            let _ = fs::remove_file(&socket);
            match error.kind() {
                ErrorKind::AddrInUse => Failure::no_answer(format!(
                    "Port {port} is taken by another program. The Mac app uses 7223 when its API \
                     is on."
                )),
                _ => cannot(&format!("Port {port} cannot be used"), &error),
            }
        })?;
        let port = door.number().unwrap_or(port);
        open(&server, door)?;
        say(&format!("Answering at http://127.0.0.1:{port}."));
    }

    if let Some(file) = asked.widget_file.clone() {
        let put = move |text: &[u8]| files::put_if_new(&file, text, 0o600);
        if let Err(error) = keep_widgets(Box::new(put), widgets_every(), &hub) {
            let what = "The widgets' file is not kept, as a thread cannot be started";
            say(&cannot(what, &error).message);
        }
    }

    let alerting = Alerting {
        notifier: Arc::new(SystemNotifier::default()),
        open: Box::new(open_app),
        every: alerts_every(),
    };
    if let Err(error) = say_alerts(alerting, &hub) {
        let what = "Nobody is told of limits, as a thread cannot be started";
        say(&cannot(what, &error).message);
    }

    if let Err(error) = take_telemetry(&pacer.data, &pacer.agents, &hub) {
        let failure = cannot(
            "Telemetry is not taken in, as a thread cannot be started",
            &error,
        );
        say(&failure.message);
    }

    if let Err(error) = run_errands(online::errands(&pacer, &places), &hub) {
        let what = "No server is asked for limits or prices, as a thread cannot be started";
        say(&cannot(what, &error).message);
    }

    let renewing = here.and_then(|here| {
        renew(here.renew(pacer.store.clone()), &hub)
            .map_err(|error| cannot("A thread cannot be started", &error))
    });
    if let Err(failure) = renewing {
        say(&format!(
            "{} This daemon does not notice a newer version: start it again after an update.",
            failure.message
        ));
    }

    follow(
        &Follow {
            engine: pacer.engine(),
            agents: &pacer.agents,
            watcher: &SystemWatcher,
            before: &|| {
                pacer.renew_prices();
                telling.before();
            },
            after: &|fresh| telling.after(fresh),
        },
        &hub,
    );
    let _ = fs::remove_file(&socket);
    Ok(())
}

/// Nobody is there to be told by anything else than the log, so it is open before anything
/// can go wrong, and what cannot be had is done without.
fn go_to_the_background() -> Result<(), Failure> {
    let data = locations()?.data;
    let log = files::make_folder(&data).and_then(|()| background::say_into(&data.join(LOG_FILE)));
    let flag = format!("--{IN_BACKGROUND}");
    let words: Vec<OsString> = std::env::args_os().skip(1).collect();
    let words = words.iter().map(OsString::as_os_str);
    // Without the word that led here, or it would go on like this for ever.
    let words: Vec<&OsStr> = words.filter(|word| *word != flag.as_str()).collect();
    let error = background::make_way(&words);
    if cfg!(target_os = "macos") {
        say(&format!("This runs as any other program does: {error}."));
    }
    if let Err(error) = log {
        say(&format!("{LOG_FILE} cannot be written: {error}."));
    }
    Ok(())
}

/// How often a daemon looks again at a store that it cannot use.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// The app has no widget drawn again any sooner than this after the last time.
const WIDGETS_EVERY: Duration = Duration::from_secs(15);
/// Somebody who is told of a limit a few seconds later has missed nothing.
const ALERTS_EVERY: Duration = Duration::from_secs(5);

fn look_again() -> Duration {
    unless_tested(LOOK_AGAIN, "PACER_TEST_LOOK_AGAIN_MS")
}

fn widgets_every() -> Duration {
    unless_tested(WIDGETS_EVERY, "PACER_TEST_WIDGETS_EVERY_MS")
}

fn alerts_every() -> Duration {
    unless_tested(ALERTS_EVERY, "PACER_TEST_ALERTS_EVERY_MS")
}

/// `usual`, but in a build for tests what `variable` says, so that none has to wait so long.
fn unless_tested(usual: Duration, variable: &str) -> Duration {
    let millis = cfg!(debug_assertions).then(|| std::env::var(variable).ok()?.parse().ok());
    millis.flatten().map_or(usual, Duration::from_millis)
}

/// The store and what is read with it, once the store can be used. A service starts a
/// daemon again and again, for ever, if it ends over a store it cannot use (a newer one,
/// a damaged file, a disk that is not there yet). This one stays, says why once, looks
/// again now and then and goes on by itself when it can. `None` when its program was
/// replaced meanwhile: the service starts the new one, which may have what it lacks.
fn open_when_it_can_be(here: Option<&Here>) -> Option<Pacer> {
    let mut said = String::new();
    let wait = look_again();
    // The program is looked at as often as it was before, and the store as often as that.
    let step = wait.min(GLANCE);
    loop {
        match Pacer::for_daemon() {
            Ok(pacer) => return Some(pacer),
            Err(failure) => {
                // A newer program is in place already, and this one ends within seconds.
                if here.is_some_and(Here::is_replaced) {
                    return None;
                }
                if failure.message != said {
                    say(&failure.message);
                    said = failure.message;
                }
            }
        }
        let mut waited = Duration::ZERO;
        while waited < wait {
            SystemClock.sleep(step);
            waited += step;
            if here.is_some_and(Here::is_replaced) {
                return None;
            }
        }
    }
}

/// Called before any thread is started, as this must be. What is told of `answering` has to
/// finish something first. `while_stdin_open`: the end of that asks for the end too.
fn end_when_asked(
    socket: PathBuf,
    while_stdin_open: bool,
) -> Result<Arc<OnceLock<Arc<Hub>>>, Failure> {
    let cannot = |error: &dyn std::fmt::Display| {
        Failure::no_answer(format!("Pacer could not start: {error}."))
    };
    let answering = Arc::new(OnceLock::new());
    let ending: Arc<OnceLock<Arc<Hub>>> = Arc::clone(&answering);
    let end = Arc::new(move || {
        if let Some(hub) = ending.get() {
            hub.stop();
            SystemClock.sleep(ENDING);
            let _ = fs::remove_file(&socket);
        }
        process::exit(0);
    });
    let asked = Arc::clone(&end);
    let watched = signals::on_end(move || {
        reports::trial_panic("signals");
        asked();
    });
    watched.map_err(|error| cannot(&error))?;
    if while_stdin_open {
        let thread = thread::Builder::new().name("stdin".to_owned());
        let started = thread.spawn(move || {
            // Nothing is ever said there. An error is an end too: nobody is known to be there.
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            end();
        });
        started.map_err(|error| cannot(&error))?;
    }
    Ok(answering)
}

fn open(server: &Server, door: Door) -> Result<(), Failure> {
    let opened = server.answer_at(door);
    opened.map_err(|error| cannot("The API cannot be started", &error))
}

/// To whoever reads the log: systemd and launchd keep what is written here.
fn say(sentence: &str) {
    // Nobody may be reading it any more.
    let _ = writeln!(io::stderr(), "{sentence}");
}

fn token(file: &Path) -> Result<Secret, Failure> {
    closed_to_others(file)?;
    let token = fs::read_to_string(file)
        .map_err(|error| cannot(&format!("{} cannot be read", file.display()), &error))?;
    match token.trim() {
        "" => Err(Failure::misused(format!("{} is empty.", file.display()))),
        token => Ok(Secret::new(token.to_owned())),
    }
}

/// A token that others can read is no token. One of the person's own is narrowed, as the other
/// files of Pacer's are; one of another's cannot be, and is refused.
fn closed_to_others(file: &Path) -> Result<(), Failure> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let Ok(found) = fs::metadata(file) else {
        // Reading it says why not.
        return Ok(());
    };
    if found.permissions().mode() & 0o077 == 0 {
        return Ok(());
    }
    let own = found.uid() == pacer_platform_native::files::user();
    if own && fs::set_permissions(file, fs::Permissions::from_mode(0o600)).is_ok() {
        return Ok(());
    }
    let path = file.display();
    Err(Failure::misused(format!(
        "{path} can be read by others on this computer, so it is no secret. Make one that only \
         you can read: `chmod 600 {path}`, or write another one."
    )))
}

fn zone() -> Box<dyn Fn(UtcMs) -> Zone + Send + Sync> {
    let kept: Mutex<Option<(UtcMs, Zone)>> = Mutex::new(None);
    Box::new(move |now| {
        reports::trial_panic("zone");
        let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
        match kept.as_ref() {
            Some((at, zone)) if (at.0..at.0 + ZONE_MS).contains(&now.0) => zone.clone(),
            _ => kept.insert((now, usage::zone(now))).1.clone(),
        }
    })
}

fn no_socket(path: &Path, error: &io::Error) -> Failure {
    if error.kind() == ErrorKind::InvalidInput {
        // Nor will it be any shorter the next time.
        return Failure::misused(format!(
            "{} is too long a name for a socket. PACER_DATA_DIR can name a folder with a shorter \
             one.",
            path.display()
        ));
    }
    cannot(
        &format!("The socket {} cannot be made", path.display()),
        error,
    )
}

fn cannot(what: &str, error: &io::Error) -> Failure {
    Failure::no_answer(format!("{what}: {error}."))
}
