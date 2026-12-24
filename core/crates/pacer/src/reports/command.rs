//! `pacer telemetry`: what is told to whom, in plain words and to the letter, and two
//! switches.

use std::ffi::OsString;
use std::fmt::Write;
use std::sync::Arc;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_domain::settings::SettingName;
use pacer_domain::{Day, UtcMs};
use pacer_platform_native::files::make_folder;
use pacer_platform_native::process::random;
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::Clock;
use pacer_reports::consent::Consent;
use pacer_reports::crash::{Crash, Place};
use pacer_reports::daily::{self, Daily};
use pacer_reports::notes;
use pacer_reports::posthog::{PostHog, Told};
use pacer_reports::problem::{Noticed, Problem, StoreWhy};
use pacer_reports::reporter::{Teller, Where, Written};
use pacer_reports::sentry::Sentry;
use pacer_reports::state::{Kept, Message, State, Waiting};
use pacer_reports::words::{Command, Doing, Function, Thread, Wrong};
use serde_json::Value as Json;

use super::{addresses, day, folder, is_carried, is_in_app, off_by_variable, switches, teller};
use crate::args::misused;
use crate::open::{Pacer, locations};
use crate::usage::zone;
use crate::{Failure, settings_file};

const HELP: &str = "\
pacer telemetry [on|off]: what Pacer tells the people who make it, and whether
it does.

  on, off           turns all of it on or off, for every shell and the
                    background service
  crashes on|off    only crash reports and performance: what went wrong in
                    Pacer's own code, how long things take and how much memory
  usage on|off      only usage data: once a day, how Pacer is used
  show              prints the next message of each kind as it would be sent

Without options it says how things stand. Whatever is started with
PACER_TELEMETRY=off or DO_NOT_TRACK=1 sends nothing either, and `pacer setup`
turns all of it off when it sees one of them.

They are the settings telemetry.crashes and telemetry.usage, so they hold on
every computer that has your settings file (`pacer config path`). On a Mac,
Pacer's app has them in its Settings too, under Privacy.
";

/// Two things have this name.
const OTHER: &str = "\
What Claude Code tells Pacer about its own requests is also called telemetry, and is
something else: it stays on this computer. `pacer setup --help` has that.
";

const NEVER: &str = "\
Never sent: prompts, answers, files, paths, names of projects, people or computers,
email addresses, accounts, logins, and error texts from anywhere but Pacer. Each
message has a random id, made for this alone: it says which came from one computer.
What you write with `pacer feedback` is sent as you wrote it, without addresses,
home folders and keys. With --local it stays here.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Thing {
    Crashes,
    Usage,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Task {
    Help,
    Say,
    Show,
    Turn(Thing, bool),
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let task = read(words)?;
    if task == Task::Help {
        return Ok(HELP.to_owned());
    }
    let here = locations()?;
    match task {
        Task::Show => return show(&here),
        Task::Turn(thing, on) => turn(&here, thing, on)?.map_err(|why| {
            let word = if on { "on" } else { "off" };
            Failure::no_answer(format!(
                "It is {word} for now, but the setting was not stored, so it may be as it was \
                 the next time the daemon starts. {why}"
            ))
        })?,
        Task::Say | Task::Help => {}
    }
    Ok(says(&Standing::of(&here)))
}

/// For setup, where somebody has said with a variable that nothing is to be told: that one
/// holds only for what is started with it, and the switches for everything. Where the
/// settings could not be changed, why: the copy beside the store holds the no all the same,
/// so that is for setup to say and no reason to stop.
pub fn turn_off(here: &Locations) -> Result<Option<String>, Failure> {
    turn(here, Thing::Both, false).map(Result::err)
}

/// Whether there is something that setup may turn off, also where this build sends nothing:
/// the next one may.
pub fn has_switch_on(here: &Locations) -> bool {
    !switches(&folder(here)).is_none()
}

/// Whether a no to it stays.
pub fn forget(here: &Locations) -> std::io::Result<bool> {
    pacer_reports::consent::forget(&folder(here))
}

/// Turns the copy beside the store at once, so that what waits is gone when this returns,
/// also when no daemon runs, and then the settings, which the app and every other door follow.
/// Where there is no store yet, the first one takes them from the copy. `Err` where nothing
/// was changed, and `Ok(Err)`, with why, where only the copy was.
fn turn(here: &Locations, thing: Thing, on: bool) -> Result<Result<(), String>, Failure> {
    let folder = folder(here);
    let unchanged =
        |error: std::io::Error| Failure::no_answer(format!("Nothing was changed: {error}."));
    make_folder(&folder).map_err(unchanged)?;
    let mut consent = switches(&folder);
    let names: &[SettingName] = match thing {
        Thing::Crashes => {
            consent.crashes = on;
            &[SettingName::TelemetryCrashes]
        }
        Thing::Usage => {
            consent.usage = on;
            &[SettingName::TelemetryUsage]
        }
        Thing::Both => {
            consent = if on { Consent::ALL } else { Consent::NONE };
            &[SettingName::TelemetryCrashes, SettingName::TelemetryUsage]
        }
    };
    let kept = Kept::new(folder.clone());
    kept.turn(consent, SystemClock.now(), random)
        .map_err(unchanged)?;
    if !Pacer::has_store(&here.data) {
        return Ok(Ok(()));
    }
    let stored = || -> Result<(), Failure> {
        let pacer = Pacer::for_limits(Arc::new(SystemClock))?;
        for name in names {
            pacer.set(name, Some(&on.into()))?;
        }
        // As the store has it now: that is what holds from here on.
        settings_file::follow_switches(&pacer, here);
        Ok(())
    };
    Ok(stored().map_err(|failure| failure.message().to_owned()))
}

struct Standing {
    consent: Consent,
    app: Option<OfApp>,
    to: Where,
    /// Of this shell, and so of this command.
    variable: Option<&'static str>,
    /// The only one who sends, if it runs, with the variable that it has itself.
    service: Option<Service>,
}

struct Service {
    off_by: Option<String>,
}

/// Where the app has the switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OfApp {
    /// And has not carried its own into the settings yet, as it was not started since.
    Unsaid,
    Said,
}

impl Standing {
    fn of(here: &Locations) -> Self {
        let is_carried = is_carried(here);
        Self {
            // What is done, which is nothing until the app has carried its own.
            consent: match is_carried {
                true => switches(&folder(here)),
                false => Consent::NONE,
            },
            app: is_in_app().then_some(match is_carried {
                true => OfApp::Said,
                false => OfApp::Unsaid,
            }),
            to: addresses(),
            variable: off_by_variable(),
            service: pacer_client::any_daemon(&here.data).map(|about| Service {
                off_by: about.reports_off_by.map(Into::into),
            }),
        }
    }

    /// What really becomes of what is on, which this shell decides nothing about. Nothing
    /// to say where it is sent, or all of it is off.
    fn really(&self) -> Option<String> {
        if self.consent.is_none() {
            return None;
        }
        let everywhere = match self.app {
            Some(_) => {
                "To turn it off everywhere: pacer telemetry off, or the app's Settings, under Privacy"
            }
            None => "To turn it off everywhere: pacer telemetry off",
        };
        Some(match (&self.service, self.variable) {
            (Some(Service { off_by: Some(name) }), _) => format!(
                "The background service was started with {name}, so it sends nothing, whatever is \
                 on\nhere."
            ),
            (Some(_), Some(name)) => format!(
                "{name} is set here. This command would send nothing, but the service does.\n\
                 {everywhere}"
            ),
            (Some(_), None) => return None,
            (None, None) => "Only the background service sends anything, and none runs.".to_owned(),
            (None, Some(name)) => format!(
                "Only the background service sends anything, and none runs. {name} is set here,\n\
                 and one that systemd or another shell starts does not know that.\n{everywhere}"
            ),
        })
    }
}

/// The name of the server in an address, which is what people know.
fn host(url: &str) -> &str {
    let url = url.strip_prefix("https://").unwrap_or(url);
    url.split('/').next().unwrap_or(url)
}

fn says(now: &Standing) -> String {
    let mut out = String::new();
    if now.to.is_nowhere() {
        out += "This build sends nothing. It was made without an address to send to, which only \
                the\nreleases of Pacer have.\n";
        return out + "\n" + OTHER;
    }
    let word = |on: bool| if on { "on" } else { "off" };
    let of = |service: &str, to: Option<&str>| {
        to.map_or_else(
            || "This build has no address for it.".to_owned(),
            |url| format!("It goes to {service} ({}).", host(url)),
        )
    };
    let sentry = of("Sentry", now.to.sentry.as_ref().map(|it| it.url.as_str()));
    let posthog = now.to.posthog.as_ref().map(|it| it.url.as_str());
    let posthog = of("PostHog", posthog);
    let (crashes, usage) = (word(now.consent.crashes), word(now.consent.usage));
    out += &format!(
        "\
Crash reports and performance: {crashes}.
  The place in Pacer's own code where something went wrong, and problems such as a
  store that cannot be opened, with the version and the kind of system.
  And how long things take and how much memory, in the message below.
  {sentry}
Usage data: {usage}.
  Once a day: the version and the kind of system, which parts of Pacer are on, plans,
  how often each command ran, tokens and costs by model, and about how many accounts,
  projects and sessions there were.
  {posthog}

{NEVER}"
    );
    if let Some(really) = now.really() {
        let _ = writeln!(out, "\n{really}");
    }
    if now.app == Some(OfApp::Unsaid) {
        out += "\nNothing is sent until Pacer's app has started once and brought its own switches \
                into the\nsettings, as you may have turned one off in an app before.\n";
    }
    out += match now.app {
        Some(_) => {
            "\nThis is of the program that counts in the background, and the app sends its own. The\n\
             switches for both are in the app's Settings, under Privacy, and `pacer telemetry off`\n\
             turns both off there too. `pacer telemetry show` prints the next messages of this\n\
             program.\n\n"
        }
        None => {
            "\n`pacer telemetry show` prints the next messages. `pacer telemetry off` turns both off,\n\
             `pacer telemetry crashes off` and `pacer telemetry usage off` one of them.\n\n"
        }
    };
    out + OTHER
}

/// For setup, before somebody says yes to a service: whether it will tell us anything.
pub fn is_told(here: &Locations) -> bool {
    !super::consent(&folder(here)).is_none()
}

/// The next message of each kind. Those that wait, or what there would be.
fn show(here: &Locations) -> Result<String, Failure> {
    let kept = Kept::new(folder(here));
    let consent = switches(&folder(here));
    let mut state = kept.look();
    let now = SystemClock.now();
    // As the daemon will take them.
    let noted = notes::look(&folder(here), state.taken);
    for note in noted {
        state.note(note, consent, now, random);
    }
    // The first message makes one.
    let who = state.id.clone().or_else(|| pacer_reports::id::new(random));
    let who = who.unwrap_or_default();
    let mut teller = teller(here)
        .ok_or_else(|| Failure::no_answer("This version cannot say its own number."))?;
    let is_nowhere = teller.to.is_nowhere();
    if is_nowhere {
        teller.to = examples();
    }
    let mut out = String::new();
    if is_nowhere {
        out += "This build sends nothing. A release would send the following.\n";
    } else if let Some(really) = Standing::of(here).really() {
        let _ = writeln!(out, "{really}");
    }
    let off = |on: bool| match on || is_nowhere {
        true => "",
        false => " It is off, so this is not sent.",
    };
    let crash = waiting(&state, |message| matches!(message, Message::Crash(_)));
    let problem = waiting(&state, |message| matches!(message, Message::Problem(_)));
    for (name, found, example) in [
        ("crash", crash, Message::Crash(a_crash(now, &teller)?)),
        (
            "problem",
            problem,
            Message::Problem(a_problem(now, &teller)),
        ),
    ] {
        let off = off(consent.crashes);
        out += &match found {
            Some(_) => format!("\nA {name} that waits to be sent.{off}\n"),
            None => format!("\nNo {name} waits to be sent. One looks like this.{off}\n"),
        };
        let message = found.unwrap_or_else(|| as_if_new(example, now));
        out += &printed(&teller, &message, &who);
    }
    out += &format!("\nHow Pacer is used.{}\n", off(consent.usage));
    out += &match waiting(&state, |message| matches!(message, Message::Usage(_))) {
        Some(message) => printed(&teller, &message, &who),
        None => match next_day(here, &state, now) {
            Some((day, daily)) => {
                let events = daily::events(&daily, &state.tally, &teller.machine, &teller.version);
                let events = events.into_iter().filter_map(|event| {
                    let id = pacer_reports::id::new(random)?;
                    Some(Told { id, event })
                });
                let message = as_if_new(Message::Usage(events.collect()), now);
                let about = match state.is_due(day, now) {
                    true => "The next message",
                    false => "The next message, as far as that day has gone",
                };
                format!(
                    "{about}. Every id in it is made by chance.\n{}",
                    printed(&teller, &message, &who)
                )
            }
            None => "Pacer has no store here yet, so there is nothing to say.\n".to_owned(),
        },
    };
    Ok(out)
}

/// Yesterday, or today when that was told already.
fn next_day(here: &Locations, state: &State, now: UtcMs) -> Option<(Day, Daily)> {
    let today = zone(now).day_of(now);
    let yesterday = Day(today.0 - 1);
    let day = match state.has_told(yesterday) {
        true => today,
        false => yesterday,
    };
    Some((day, day::of_store(here, day)?))
}

fn waiting(state: &State, is_it: impl Fn(&Message) -> bool) -> Option<Waiting> {
    let mut waiting = state.waiting.iter();
    waiting.find(|waiting| is_it(&waiting.message)).cloned()
}

fn as_if_new(message: Message, now: UtcMs) -> Waiting {
    Waiting {
        id: pacer_reports::id::new(random).unwrap_or_default(),
        at: now,
        message,
    }
}

/// Byte for byte what goes out, but for the spaces that make it readable.
fn printed(teller: &Teller, message: &Waiting, who: &str) -> String {
    let letter = teller.letter(message, who);
    let Some(Written { url, body, .. }) = letter else {
        return "This build has no address for it.\n".to_owned();
    };
    let mut out = format!("To {url}\n");
    for line in String::from_utf8_lossy(&body).lines() {
        let line: Json = serde_json::from_str(line).unwrap_or_default();
        out += &format!("{line:#}\n");
    }
    out
}

/// For a build that has none.
fn examples() -> Where {
    Where {
        sentry: Sentry::read("https://key@sentry.example/1"),
        posthog: PostHog::read("token", "https://posthog.example"),
    }
}

fn a_crash(now: UtcMs, teller: &Teller) -> Result<Crash, Failure> {
    let functions = [
        "<pacer_engine::catch_up::Engine>::catch_up",
        "pacer_daemon::follow::follow",
        "pacer::daemon::run",
        "pacer::main",
    ];
    Ok(Crash {
        at: now,
        version: teller.version.clone(),
        command: Command::of("daemon"),
        thread: Thread::of("main"),
        wrong: Wrong::of("a list ended before its index"),
        place: Place::of("crates/engine/src/catch_up.rs", 290),
        stack: functions.into_iter().filter_map(Function::read).collect(),
        after: 4_000,
    })
}

fn a_problem(now: UtcMs, teller: &Teller) -> Noticed {
    Noticed {
        at: now,
        version: teller.version.clone(),
        problem: Problem::Store {
            why: StoreWhy::Failed,
            doing: Doing::of("opening the store"),
            code: Some(14),
        },
    }
}

fn read(words: Vec<OsString>) -> Result<Task, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let mut said = vec![];
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Task::Help),
            Value(word) => said.push(word.string().map_err(misused)?),
            other => return Err(misused(other.unexpected())),
        }
    }
    let said: Vec<_> = said.iter().map(String::as_str).collect();
    match said[..] {
        [] => Ok(Task::Say),
        ["show"] => Ok(Task::Show),
        ["crashes", "on"] => Ok(Task::Turn(Thing::Crashes, true)),
        ["crashes", "off"] => Ok(Task::Turn(Thing::Crashes, false)),
        ["usage", "on"] => Ok(Task::Turn(Thing::Usage, true)),
        ["usage", "off"] => Ok(Task::Turn(Thing::Usage, false)),
        ["on"] => Ok(Task::Turn(Thing::Both, true)),
        ["off"] => Ok(Task::Turn(Thing::Both, false)),
        _ => Err(Failure::misused(
            "`pacer telemetry` takes `on` or `off`, alone or after `crashes` or `usage`, or \
             `show`, or nothing.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Task, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn two_switches_and_a_look() {
        assert_eq!(parse(""), Ok(Task::Say));
        assert_eq!(parse("show"), Ok(Task::Show));
        assert_eq!(parse("crashes off"), Ok(Task::Turn(Thing::Crashes, false)));
        assert_eq!(parse("usage on"), Ok(Task::Turn(Thing::Usage, true)));
        assert_eq!(parse("off"), Ok(Task::Turn(Thing::Both, false)));
        assert_eq!(parse("on"), Ok(Task::Turn(Thing::Both, true)));
        assert_eq!(parse("--help"), Ok(Task::Help));
        for wrong in ["usage", "all off", "usage off now", "off now", "--off"] {
            assert_eq!(parse(wrong).unwrap_err().code, 1, "{wrong}");
        }
    }

    fn standing() -> Standing {
        Standing {
            consent: Consent::ALL,
            app: None,
            to: examples(),
            variable: None,
            service: Some(Service { off_by: None }),
        }
    }

    #[test]
    fn it_says_what_is_on_and_where_it_goes() {
        let all = says(&standing());
        assert!(all.contains("Crash reports and performance: on."), "{all}");
        assert!(all.contains("It goes to Sentry (sentry.example)."), "{all}");
        assert!(
            all.contains("It goes to PostHog (posthog.example)."),
            "{all}"
        );
        assert!(all.lines().all(|line| line.chars().count() <= 88), "{all}");
        let off = says(&Standing {
            consent: Consent {
                usage: false,
                ..Consent::ALL
            },
            service: None,
            ..standing()
        });
        assert!(off.contains("Usage data: off."), "{off}");
        assert!(off.contains("none runs"), "{off}");
        let nowhere = says(&Standing {
            to: Where::default(),
            ..standing()
        });
        assert!(
            nowhere.starts_with("This build sends nothing."),
            "{nowhere}"
        );
        assert!(!nowhere.contains("on."), "{nowhere}");
    }

    #[test]
    fn in_an_app_it_says_where_the_switches_are() {
        let of = |app, consent| {
            let said = says(&Standing {
                app: Some(app),
                consent,
                ..standing()
            });
            assert!(
                said.lines().all(|line| line.chars().count() <= 88),
                "{said}"
            );
            assert!(
                said.contains("in the app's Settings, under Privacy"),
                "{said}"
            );
            assert!(
                said.contains("`pacer telemetry off`\nturns both off there too"),
                "{said}"
            );
            said
        };
        assert!(!of(OfApp::Said, Consent::ALL).contains("Nothing is sent"));
        assert!(of(OfApp::Unsaid, Consent::NONE).contains("Nothing is sent until Pacer's app"));
        assert!(!of(OfApp::Said, Consent::NONE).contains("Nothing is sent until Pacer's app"));
        let variable = Standing {
            app: Some(OfApp::Said),
            variable: Some("DO_NOT_TRACK"),
            ..standing()
        };
        assert!(variable.really().unwrap().ends_with("under Privacy"));
    }

    #[test]
    fn what_a_shell_has_is_not_what_the_service_does() {
        let with = |variable, service: Option<Option<&str>>| Standing {
            variable,
            service: service.map(|off_by| Service {
                off_by: off_by.map(str::to_owned),
            }),
            ..standing()
        };
        assert_eq!(with(None, Some(None)).really(), None);
        assert_eq!(
            with(Some("DO_NOT_TRACK"), Some(None)).really().unwrap(),
            "DO_NOT_TRACK is set here. This command would send nothing, but the service does.\n\
             To turn it off everywhere: pacer telemetry off"
        );
        // As in a container that was given it.
        let both = with(Some("DO_NOT_TRACK"), Some(Some("DO_NOT_TRACK")));
        assert!(both.really().unwrap().contains("it sends nothing"));
        let elsewhere = with(None, Some(Some("PACER_TELEMETRY")));
        assert!(says(&elsewhere).contains("started with PACER_TELEMETRY"));
        let none = with(Some("DO_NOT_TRACK"), None).really().unwrap();
        assert!(none.contains("none runs") && none.ends_with("pacer telemetry off"));
        let off = Standing {
            consent: Consent::NONE,
            ..with(Some("DO_NOT_TRACK"), Some(None))
        };
        assert_eq!(off.really(), None);
    }
}
