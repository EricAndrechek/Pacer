//! `pacer daemon`: in the foreground, for systemd, launchd or a terminal to run.

use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use std::{fs, process, thread};

use pacer_api::{About, SOCKET, Transcripts};
use pacer_daemon::{
    Alerting, Door, Follow, GLANCE, Hub, OnDisk, OnlyOne, Parts, ROOM_FILE, Room, Server,
    TokenFile, endpoints, follow, keep_port, keep_room, keep_settings_file, keep_widgets, only_one,
    renew, run_errands, say_alerts, take_telemetry,
};
use pacer_domain::settings::SettingName;
use pacer_domain::{LimitId, UtcMs, Zone};
use pacer_platform_native::{
    SystemClock, SystemNotifier, SystemWatcher, background, files, hear_presses_during, open_app,
    signals,
};
use pacer_ports::{Clock, Store, Views};
use pacer_store_sqlite::SqliteStore;

use self::log::{TIME_LEN, say};
use crate::args::{DaemonArgs, IN_BACKGROUND};
use crate::foresight::{self, Foresight};
use crate::live::Live;
use crate::open::{Pacer, VERSION, build, locations, window_names};
use crate::reports::{self, Telling};
use crate::settings_file::{self, Keeping};
use crate::setup::{LOG_FILE, keep_log_short};
use crate::spend_forecast::SpendSight;
use crate::update::{self, Here};
use crate::{Failure, imported, memory, online, parts, usage};

/// What tells Pacer's makers, as the daemon has it: the copy of the switches beside the store
/// is off before an "off" is stored, and follows a change of them before the API says it is
/// done; and the Mac app says there when it has carried its own.
struct Switches {
    places: pacer_platform_native::Locations,
    store: Arc<dyn Store>,
    /// With the thread that keeps the settings file, which turns the copy too.
    told: reports::Told,
}

impl pacer_daemon::Reports for Switches {
    fn turning_off(&self, name: &SettingName) {
        settings_file::turning_off(&self.places, name);
    }

    fn changed(&self, name: &SettingName) {
        let store = self.store.as_ref();
        settings_file::switch_changed(&self.places, store, &self.told, name);
    }

    fn is_carried(&self) -> bool {
        reports::is_carried(&self.places)
    }

    fn carry(&self) -> io::Result<()> {
        reports::carry(&self.places)
    }
}

/// Once asked to end, it has this long to finish. What it was taking in then is taken in
/// the next time, as after a power cut.
const ENDING: Duration = Duration::from_millis(700);

pub(crate) mod log;

/// The zone is asked for anew after this long: a laptop travels.
const ZONE_MS: i64 = 60 * 1000;

/// Returns the exit code.
pub fn run(asked: &DaemonArgs) -> Result<u8, Failure> {
    if asked.in_background {
        go_to_the_background()?;
    }
    // After that: stderr is the log's file by then.
    log::begin();
    parts::end_with_each();
    // Before any other thread allocates.
    pacer_platform_native::memory::keep_in_few_places();
    pacer_platform_native::process::keep_memory_private();
    // Early, or a version that comes meanwhile would be taken for this one.
    let here = Here::find();
    update::after_an_update();
    let places = locations()?;
    let socket = Arc::new(Socket::at(places.data.join(SOCKET)));
    let answering = end_when_asked(Arc::clone(&socket), asked.while_stdin_open)?;
    // Before the store, which may be what there is to tell about.
    let telling = Telling::start(&places, say);
    let Some(pacer) = open_when_it_can_be(here.as_ref().ok()) else {
        return Ok(0);
    };
    telling.knows(&pacer);
    let clock: Arc<dyn Clock> = crate::clock::of_daemon();
    let only =
        only_one(&pacer.data).map_err(|error| cannot("The data folder cannot be used", &error))?;
    let Some(only) = only.map(Arc::new) else {
        return runs_already(&pacer.data);
    };
    only.begins(clock.now());
    // Not before that: the log is the other one's too, and what it said would be gone.
    keep_log_short(&pacer.data);
    // Everything here asks for the limits after each news, and every command that waits now
    // and then.
    pacer.store.remember_limits();
    let store: Arc<dyn Store> = Arc::clone(&pacer.store) as Arc<dyn Store>;
    let mut about = About::new(VERSION, store.id().to_string(), &endpoints());
    about.build = build();
    about.store_version = Some(pacer_store_sqlite::SCHEMA);
    about.reports_off_by = reports::off_by_variable().map(Into::into);
    let hub = Hub::new(Parts {
        about,
        store,
        clock: Arc::clone(&clock),
        zone: zone(),
        names: window_names(),
        token: TokenFile::of(&pacer.data),
        switcher: online::switcher(&places),
        say: Box::new(say),
    });

    // The live estimates read again every few seconds while a limit moves, on a connection of
    // their own, opened now: no answer waits for one, or opens one, while they read.
    let live_store =
        SqliteStore::open(&pacer.data).map_or_else(|_| Arc::clone(&pacer.store), Arc::new);
    let (pages, live_pages, counted, spent) = (
        Arc::clone(&pacer.store),
        Arc::clone(&live_store),
        live_store,
        Arc::clone(&pacer.store),
    );
    let prices = pacer.shared_rules();
    hub.forecast_with(|told| {
        let told: Arc<dyn Fn() + Send + Sync> = Arc::from(told);
        let page =
            move |limit: &LimitId, time, most| Ok(pages.limit_page(limit, time, most)?.value);
        let live_page =
            move |limit: &LimitId, time, most| Ok(live_pages.limit_page(limit, time, most)?.value);
        let counted = move |time, most| Ok(counted.counted(time, most)?.value);
        let live = Live::new(
            Box::new(live_page),
            Box::new(counted),
            prices,
            Arc::clone(&clock),
            Arc::clone(&told),
            Box::new(say),
        );
        live.begin();
        let told = move || told();
        let spending = move |accounts: &[_]| foresight::spend(&*spent, accounts);
        let foresight = Foresight::new(Box::new(page), clock, Box::new(told), Box::new(say));
        Box::new(foresight.with_live(live).spending(Box::new(spending)))
    });
    let used = Arc::clone(&pacer.store);
    hub.forecast_spend_with(|told| {
        let read = move |query: &_| Ok(used.usage(query)?.value);
        Box::new(SpendSight::new(Box::new(read), told, Box::new(say)))
    });

    // Before the API answers too: a command's look at the limits, in one question.
    let (looked_at, told_at) = (Arc::clone(&pacer.store), Arc::clone(&pacer.inbox));
    let agent = pacer.agents[0].id.clone();
    if let Some(looks) = crate::gate::Answerer::new(looked_at, told_at, agent) {
        hub.look_with(Box::new(looks));
    }
    // And a gate or a status that the small program of a session hands on, which looks there.
    #[cfg(unix)]
    hub.run_with(Box::new(crate::gate::HandedOn::new(places.clone())));
    // Each that waits there for news keeps a connection open.
    let open = pacer_platform_native::process::open_files_up_to(pacer_daemon::OPEN_FILES);
    hub.may_open(open);

    // Before the API answers: a switch turned off there is followed before that is said.
    let told = reports::Told::default();
    hub.reports_with(Box::new(Switches {
        places: places.clone(),
        store: Arc::clone(&pacer.store) as Arc<dyn Store>,
        told: told.clone(),
    }));

    let (folder, transcripts) = (pacer.data.clone(), Arc::clone(&pacer.transcripts));
    hub.on_disk(Box::new(move |is_read| OnDisk {
        folder: folder.to_str().map(Into::into),
        bytes: store_bytes(&folder),
        transcripts: is_read.then(|| {
            let (files, bytes) = transcripts.on_disk();
            Transcripts { files, bytes }
        }),
        import: imported::last(&folder),
    }));
    let _ = answering.set((Arc::clone(&hub), Arc::clone(&only)));
    pacer_daemon::give_memory_back_with(pacer_platform_native::memory::give_back);
    let door = socket.open()?;
    let opened = Server::new(&hub).answer_at(door);
    opened.map_err(|error| cannot("The API cannot be started", &error))?;
    say(&format!("Answering at {}.", socket.path.display()));
    if let Err(error) = keep_port(&hub, port_again()) {
        let what = "No port is opened, whatever is set, as a thread cannot be started";
        say(&cannot(what, &error).message);
    }

    let settings = Keeping::new(places.clone(), Arc::clone(&pacer.store) as Arc<dyn Store>);
    let settings = settings.sharing(told);
    if let Err(error) = keep_settings_file(Box::new(settings), Arc::new(SystemWatcher), &hub) {
        let what = "The settings file is not kept, as a thread cannot be started";
        say(&cannot(what, &error).message);
    }

    if let Some(file) = &asked.widget_file {
        let file = in_home(file, &places.home);
        let put = move |text: &[u8]| files::put_if_new(&file, text, 0o600);
        if let Err(error) = keep_widgets(Box::new(put), widgets_every(), &hub) {
            let what = "The widgets' file is not kept, as a thread cannot be started";
            say(&cannot(what, &error).message);
        }
    }

    // Beside the socket: the plugin for agents reads it while a session waits, and asks the gate
    // only when it says that there may be room.
    let room = places.data.join(ROOM_FILE);
    let (seen, touched) = (room.clone(), room.clone());
    let at = room.to_string_lossy().into_owned();
    let put = move |text: &[u8]| files::put_if_new(&room, text, 0o600);
    let seen = move || fs::read(&seen).ok();
    let room = Room {
        at,
        put: Box::new(put),
        seen: Box::new(seen),
        touch: Box::new(move || files::touch(&touched)),
    };
    if let Err(error) = keep_room(room, &hub) {
        let what =
            "Paused sessions wait with a program of their own, as a thread cannot be started";
        say(&cannot(what, &error).message);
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

    let mut errands = online::errands(&pacer, &places, &hub);
    errands.push(memory::errand());
    if let Err(error) = run_errands(errands, &hub) {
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

    let following = hear_presses_during("follow", || {
        follow(
            &Follow {
                engine: pacer.engine(),
                agents: &pacer.agents,
                watcher: &SystemWatcher,
                before: &|| {
                    pacer.renew_prices();
                    telling.before();
                },
                after: &|fresh| {
                    hub.limits_said_again(pacer.inbox.said_again());
                    telling.after(fresh);
                },
            },
            &hub,
        );
    });
    following.map_err(|error| cannot("A thread cannot be started", &error))?;
    socket.remove();
    only.ends_as_meant();
    Ok(0)
}

/// Not a failure to try again: a service that did would start this every few seconds for as
/// long as the other one runs. launchd does, so it is not said again where it was the last
/// thing that was said, or the log would soon be full of it.
fn runs_already(data: &Path) -> Result<u8, Failure> {
    let failure = Failure::misused(format!("A daemon runs already for {}.", data.display()));
    let was_said = log_ends_with(&data.join(LOG_FILE), &failure.said());
    if !was_said {
        say(&failure.said());
    }
    Ok(failure.code)
}

/// Whether what this says goes to `log`, and `line` is the last one there, with or without
/// the time that starts it.
fn log_ends_with(log: &Path, line: &str) -> bool {
    let ends = || -> io::Result<bool> {
        let own = io::stderr().as_fd().try_clone_to_owned()?;
        let (own, mut log) = (fs::File::from(own).metadata()?, fs::File::open(log)?);
        let there = log.metadata()?;
        if (own.dev(), own.ino()) != (there.dev(), there.ino()) {
            return Ok(false);
        }
        // The line as it was said, or after the time that starts it, and a byte more to see
        // where the line begins.
        let take = there.len().min((line.len() + TIME_LEN + 2) as u64);
        let mut tail = vec![0; take as usize];
        log.seek(SeekFrom::End(-(take as i64)))?;
        log.read_exact(&mut tail)?;
        let tail = String::from_utf8_lossy(&tail);
        let Some(last) = tail
            .strip_suffix('\n')
            .and_then(|tail| tail.strip_suffix(line))
        else {
            return Ok(false);
        };
        let begins_the_line = last.is_empty() && take == there.len() || last.ends_with('\n');
        Ok(begins_the_line || last.len() == TIME_LEN && !last.contains('\n'))
    };
    ends().unwrap_or(false)
}

/// Where commands ask the daemon.
struct Socket {
    path: PathBuf,
    /// Which file it is, once it is there.
    made: OnceLock<(u64, u64)>,
}

impl Socket {
    fn at(path: PathBuf) -> Self {
        Self {
            path,
            made: OnceLock::new(),
        }
    }

    fn number(&self) -> Option<(u64, u64)> {
        let file = fs::symlink_metadata(&self.path).ok()?;
        Some((file.dev(), file.ino()))
    }

    fn open(&self) -> Result<Door, Failure> {
        let door = Door::socket(&self.path).map_err(|error| no_socket(&self.path, &error))?;
        if let Some(number) = self.number() {
            let _ = self.made.set(number);
        }
        Ok(door)
    }

    /// Only its own: where the folder was deleted and made anew, the next daemon may answer
    /// there already.
    fn remove(&self) {
        if self.made.get().copied() == self.number() {
            let _ = fs::remove_file(&self.path);
        }
    }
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
/// How often it tries again to have the API's port, when it cannot.
const PORT_AGAIN: Duration = Duration::from_secs(10);
/// The app has no widget drawn again any sooner than this after the last time.
const WIDGETS_EVERY: Duration = Duration::from_secs(15);
/// Somebody who is told of a limit a few seconds later has missed nothing.
const ALERTS_EVERY: Duration = Duration::from_secs(5);

fn look_again() -> Duration {
    unless_tested(LOOK_AGAIN, "PACER_TEST_LOOK_AGAIN_MS")
}

fn port_again() -> Duration {
    unless_tested(PORT_AGAIN, "PACER_TEST_PORT_AGAIN_MS")
}

fn widgets_every() -> Duration {
    unless_tested(WIDGETS_EVERY, "PACER_TEST_WIDGETS_EVERY_MS")
}

/// A file of launchd's is the same one for everybody, and launchd knows no `~` as a shell does.
fn in_home(file: &Path, home: &Path) -> PathBuf {
    file.strip_prefix("~")
        .map_or_else(|_| file.to_owned(), |rest| home.join(rest))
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

/// What there is to end.
type Running = (Arc<Hub>, Arc<OnlyOne>);

/// Called before any thread is started, as this must be. What is told of `answering` has to
/// finish something first. `while_stdin_open`: the end of that asks for the end too.
fn end_when_asked(
    socket: Arc<Socket>,
    while_stdin_open: bool,
) -> Result<Arc<OnceLock<Running>>, Failure> {
    let cannot = |error: &dyn std::fmt::Display| {
        Failure::no_answer(format!("Pacer could not start: {error}."))
    };
    let answering = Arc::new(OnceLock::new());
    let ending: Arc<OnceLock<Running>> = Arc::clone(&answering);
    let end = Arc::new(move || {
        if let Some((hub, only)) = ending.get() {
            hub.stop();
            SystemClock.sleep(ENDING);
            socket.remove();
            only.ends_as_meant();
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

/// The store with what SQLite keeps beside it.
fn store_bytes(data: &Path) -> u64 {
    let files = ["store.sqlite", "store.sqlite-wal", "store.sqlite-shm"];
    let blocks = files.map(|name| fs::metadata(data.join(name)).map_or(0, |file| file.blocks()));
    blocks.iter().sum::<u64>() * 512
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
