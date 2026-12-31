//! `pacer gate` and the commands around it: stop in time, and go on when there is
//! room. `core/docs/gate.md` has the rules, whose ids stand in comments here, and
//! `pacer_domain::gate` the arithmetic.
//!
//! The words, the streams and the exit codes are those of the Mac app's `pacer`.
//! Agents, hooks and scripts read them, and the recorded cases hold every line.

mod feedback;
mod file;
#[cfg(unix)]
mod handed;
mod help;
mod known;
mod look;
mod mode;
mod newer;
mod options;
mod others;
mod own;
mod pacing;
mod report;
mod rotation;
mod say;
mod settings;
mod sight;
mod spare;
mod status;
mod terminal;
mod wait;
mod words;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;

use pacer_domain::gate::{Anchor, Heartbeat, Outlook, Stop, go_end, go_life, outlook, pause};
use pacer_domain::{UtcMs, Zone};

use file::{Contents, Locked, Since, StateFile, Trip, Verdict, session_tag};
use known::{Io, Known, Trouble};
use options::{NotRead, Options};
use pacing::Pacing;
use say::{Prospect, Told};
use settings::Settings;
use sight::Sight;
use wait::Along;
use words::{Clock, human, number};

pub use feedback::Passed;
#[cfg(unix)]
pub use handed::HandedOn;
pub use look::{Answerer, spare_folders};
pub use options::Task;
pub use terminal::{feedback, mode, run};
pub use words::short;

/// The environment, as it was when the program started.
#[derive(Debug, Clone, Default)]
struct Env(BTreeMap<String, String>);

impl Env {
    /// One that is set to nothing is not set.
    fn get(&self, name: &str) -> Option<&str> {
        let value = self.0.get(name).map(String::as_str);
        value.filter(|value| !value.is_empty())
    }
}

impl FromIterator<(String, String)> for Env {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(all: T) -> Self {
        Self(all.into_iter().collect())
    }
}

thread_local! {
    /// The process that the command on this thread is, where that is not this one: a daemon
    /// runs it for the small program that handed it on, whose process it is (`handed.rs`).
    static PROCESS: Cell<Option<u32>> = const { Cell::new(None) };
}

/// The number of the process that this command is: what it asks the daemon is named by it.
fn process_id() -> u32 {
    PROCESS.get().unwrap_or_else(std::process::id)
}

/// Whether this thread runs a command for the small program that handed it on (`handed.rs`).
/// What goes wrong in it is not this daemon's to tell: the small program runs the command
/// again by itself, which tells it once, as its own.
pub fn runs_for_another() -> bool {
    PROCESS.get().is_some()
}

/// What a program that switches this computer's login wrote lately (R1), and where it does.
pub fn heartbeat(now: UtcMs) -> (PathBuf, Option<Heartbeat>) {
    let env = terminal::variables_of(std::env::vars_os());
    (rotation::path(&env), rotation::read(&env, now))
}

/// Where sessions leave verdicts for each other, the Mac app's too.
fn pace_folder(env: &Env) -> PathBuf {
    let home = env.get("HOME").unwrap_or("/");
    PathBuf::from(home).join(".claude/pace")
}

/// The end of a command, with its exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Exit(u8);

const GO: Exit = Exit(0);
const MISUSED: Exit = Exit(1);
const NO_PACER: Exit = Exit(2);
const UNKNOWN: Exit = Exit(3);
const NOT_SET_UP: Exit = Exit(4);
const PAUSE: Exit = Exit(10);
const TOO_FAR: Exit = Exit(20);
/// A wait that was started by a program which ended meanwhile (`--end-with-parent`).
const ORPHANED: Exit = Exit(30);

/// One run of one command.
struct Gate<'a> {
    env: &'a Env,
    io: &'a mut dyn Io,
    known: &'a mut dyn Known,
    zone: &'a Zone,
    asked: Options,
    settings: Settings,
    pacing: Pacing,
    file: StateFile,
    /// This process holds the lock beside the file already.
    has_lock: bool,
    /// Someone is looking at the screen, so it asks again only for what is there in a
    /// moment.
    hurried: bool,
    /// What goes to stdout is for nobody: a `status` is gating again.
    muted: bool,
    /// Who started this run, when it is to end with them.
    parent: Option<u32>,
    /// Whether this work is in a folder whose work waits for spare capacity (H1), as of the
    /// last look.
    listed: Option<bool>,
    /// A wait goes by the model that its session's own thread asked last (`own.rs`).
    by_own_model: bool,
    /// When this run began, and its file as it was then: where a daemon runs it for the small
    /// program, which can run it again meanwhile ([`Gate::write`]).
    began: Option<(UtcMs, Contents)>,
}

/// Answers `task`, whose words are still in `words`.
fn answer(
    task: Task,
    words: &mut lexopt::Parser,
    env: &Env,
    io: &mut dyn Io,
    known: &mut dyn Known,
    zone: &Zone,
) -> Exit {
    let read = Options::read(words, env).and_then(|asked| {
        let pacing = Pacing::find(asked.pacing.as_deref(), env).map_err(NotRead::Wrong)?;
        Ok((asked, pacing))
    });
    let (asked, (pacing, _, warnings)) = match read {
        Ok(read) => read,
        Err(NotRead::Help) => {
            io.out(&help::text(task));
            return GO;
        }
        Err(NotRead::Wrong(what)) => {
            io.err(&format!("pace: {what}\n"));
            return MISUSED;
        }
    };
    // From the build before this one, which said all that there is to say of the beginning.
    let along = (task == Task::Wait).then(|| Along::left_in(env)).flatten();
    // On stderr, so that a verdict on stdout reads as it always does.
    for warning in warnings.iter().filter(|_| along.is_none()) {
        io.err(&format!("pace: {warning}.\n"));
    }
    let parent = asked.end_with_parent.then(|| io.parent()).flatten();
    let file = state_file(asked.state.clone(), env);
    let began = runs_for_another().then(|| {
        let then = file.read().unwrap_or_else(Contents::none);
        (io.now(), then)
    });
    let mut gate = Gate {
        env,
        io,
        known,
        zone,
        settings: Settings::of(&asked),
        pacing,
        file,
        asked,
        has_lock: false,
        hurried: false,
        muted: false,
        parent,
        listed: None,
        by_own_model: false,
        began,
    };
    if let Some(along) = along {
        return gate.goes_on(along).unwrap_or_else(|exit| exit);
    }
    // Those that read the limits know whose they are first. `status` reads a file.
    if task != Task::Status {
        gate.settings.default_model(&gate.asked, gate.env);
        gate.find_model();
    }
    let done = match task {
        Task::Gate => {
            // Asked by whoever waits a pause out with no wait of its own: the pause is judged as
            // the wait would hold it (T2), not by the limit of now.
            let held = gate.asked.hold.then(|| gate.held_on_file()).flatten();
            gate.gate(held)
        }
        Task::Status => gate.status(),
        Task::Wait => gate.wait(),
        Task::Safecap => gate.safecap(),
        Task::Report => gate.report(),
        Task::Accounts => gate.accounts(),
        Task::Json => gate.json(),
    };
    done.unwrap_or_else(|exit| exit)
}

/// Each session has its own, so that the pause of one is not another's (S1).
fn state_file(asked: Option<PathBuf>, env: &Env) -> StateFile {
    let folder = pace_folder(env);
    let named = asked.or_else(|| env.get("PACE_STATE").map(PathBuf::from));
    let named = named.or_else(|| {
        let run = env.get("PACE_RUN")?;
        Some(folder.join(format!("state-{run}.json")))
    });
    if let Some(path) = named {
        return StateFile {
            path,
            of_session: false,
        };
    }
    let tag = session_tag(env.get("CLAUDE_CODE_SESSION_ID"));
    StateFile {
        of_session: tag.is_some(),
        path: folder.join(match tag {
            Some(tag) => format!("state-session-{tag}.json"),
            None => "state.json".to_owned(),
        }),
    }
}

impl Gate<'_> {
    /// `held` is the pause to hold to, if any (T2).
    fn gate(&mut self, held: Option<Anchor>) -> Result<Exit, Exit> {
        if self.file.of_session {
            self.file.prune_sessions(self.io.now());
        }
        let sight = match self.read() {
            Ok(sight) => sight,
            Err(trouble) => {
                // No limits to judge by are no word of spare capacity (H3).
                if let Some(waits) = self.waits_for_spare(None, false) {
                    self.say_held(None, &waits, held.as_ref());
                    return Ok(PAUSE);
                }
                // The wait that takes the pause on holds it at its limit (T2): an `unknown` in
                // its place would leave it nothing to hold. Nor does a hold end by silence (H4).
                let on_file = self.asked.hold.then(|| self.on_file()).flatten();
                let stands = held.is_some() || on_file.is_some_and(|it| it.waits_for_spare());
                if !stands {
                    self.record_unknown(None, &not_gating(trouble.name()));
                }
                self.tell(&trouble);
                if trouble.name() == "off" {
                    self.out("pace: no Pacer — proceeding ungated.");
                }
                return Err(exit_of(&trouble));
            }
        };
        if let Some(held) = held {
            // Nobody asks again in a moment, as whoever waits does.
            let sight = match self.asked.hold {
                true => sight,
                false => self.catch_up_with_login(sight),
            };
            return self.hold(held, &sight);
        }
        self.check_window(&sight, true)?;
        // Before a look that waits for the limits to follow a switch, which is no use here.
        let mut waits = self.waits_for_spare(Some(&sight), false);
        let by_last = waits.is_none() && self.can_go_by_the_last(&sight);
        let sight = match waits {
            Some(_) => sight,
            None if by_last => self.go_by_the_last(sight),
            None => self.catch_up_with_login(sight),
        };
        if waits.is_none() && self.listed == Some(true) {
            // For longer than others, who are judged by the login before after a minute.
            let is_ahead = self.login_ahead_of_wait(&sight).is_some();
            // And what was spare can be gone since it looked for a request.
            if is_ahead || by_last {
                waits = self.waits_for_spare(Some(&sight), is_ahead);
            }
        }
        let stop = pause(&sight.binding, self.settings.bar());
        if let Some(waits) = waits {
            let beneath = stop.map(|stop| Anchor::new(stop, sight.now));
            self.say_held(Some(&sight), &waits, beneath.as_ref());
            return Ok(PAUSE);
        }
        let Some(stop) = stop else {
            // The forecast that `--eta` asks for is stage 4 of `docs/core-design.md`. A
            // pause stands without it, and a go would have been another one.
            if self.settings.eta > 0 {
                self.err("pace: --eta is off: this Pacer has no forecast yet. Gated without it.");
            }
            let until = self.record_go(&sight, None);
            let line = self.told(&sight).go(until);
            self.out(&line);
            return Ok(GO);
        };
        let prospect = self.say_pause(&sight, &stop);
        if self.pacing == Pacing::Informed
            && let Some(line) = self.told(&sight).others(prospect, true)
        {
            self.out(&line);
        }
        Ok(PAUSE)
    }

    /// Records a pause and tells it. Returns what a switch of login would do for it.
    fn say_pause(&mut self, sight: &Sight, stop: &Stop) -> Prospect {
        let max_wait = self.asked.max_wait;
        let look = sight.look(None);
        let (outlook, room) = outlook(&look, &stop.account, stop.resets_in, max_wait);
        let prospect = Prospect { outlook, room };
        let reason = self.told(sight).reason(stop);
        let note = format!("{reason}; resets in {}", human(stop.resets_in));
        self.record_pause(sight, stop, stop.resets_in, outlook, &note);
        let line = self.told(sight).pause(stop, prospect);
        self.out(&line);
        prospect
    }

    /// Whoever started this run has ended, and `--end-with-parent` said to go with them.
    fn is_orphaned(&self) -> bool {
        self.parent
            .is_some_and(|started_by| self.io.parent() != Some(started_by))
    }

    fn orphaned(&mut self) -> Exit {
        self.err("pace: the program that started this wait has ended, so the wait ends too.");
        ORPHANED
    }

    fn find_model(&mut self) {
        if self.settings.model == "auto" {
            let session = self.find_session();
            self.settings.find_model(&session.models);
        }
    }

    fn told<'b>(&'b self, sight: &'b Sight) -> Told<'b> {
        Told {
            settings: &self.settings,
            sight,
            pacing: self.pacing,
            in_session: self.env.get("CLAUDE_CODE_SESSION_ID").is_some(),
            clock: self.clock(),
            max_wait: self.asked.max_wait,
            max_age: self.asked.max_age,
            for_spare: self.listed == Some(true),
        }
    }

    fn clock(&self) -> Clock<'_> {
        Clock {
            zone: self.zone,
            now: self.io.now(),
        }
    }

    // What goes into the file.

    /// Returns until when it holds. `note` is why there is room, when that is worth
    /// more than the levels.
    fn record_go(&mut self, sight: &Sight, note: Option<String>) -> Option<UtcMs> {
        let end = go_end(&sight.binding, self.settings.bar());
        let mut life = go_life(end.as_ref(), self.asked.max_age);
        if sight.ahead.is_some() || self.settings.is_last || self.listed == Some(true) {
            // Until the limits follow the login, or a request tells the model (W4); and spare
            // capacity can be gone in a moment (H5).
            life = life.min(60.0);
        }
        let until = UtcMs(self.io.now().0 + (life * 1000.0) as i64);
        let note = note.unwrap_or_else(|| self.told(sight).levels());
        let mut verdict = self.verdict("go", Some(sight), &note);
        verdict.go_until = Some(until);
        self.write(&verdict, Some(sight.now));
        Some(until)
    }

    fn record_pause(
        &mut self,
        sight: &Sight,
        stop: &Stop,
        left: Option<i64>,
        outlook: Outlook,
        note: &str,
    ) {
        let mut verdict = self.verdict("paused", Some(sight), note);
        verdict.trip = Some(Trip {
            label: stop.label.clone(),
            id: stop.id.clone(),
            account: stop.account.clone(),
            used: number(stop.percent),
            limit: number(stop.limit),
        });
        verdict.from_before = sight.session.before.as_ref() == Some(&stop.account);
        verdict.resets_in = left;
        verdict.switch = file::outlook_word(outlook);
        self.write(&verdict, Some(sight.now));
    }

    /// `sight` is the last there was, if any.
    fn record_unknown(&mut self, sight: Option<&Sight>, note: &str) {
        let verdict = self.verdict("unknown", sight, note);
        self.write(&verdict, sight.map(|sight| sight.now));
    }

    fn verdict(&mut self, status: &'static str, sight: Option<&Sight>, note: &str) -> Verdict {
        let now = self.io.now();
        let login = self.known.default_login(now);
        let session = match sight {
            Some(sight) => sight.session.clone(),
            None => self.find_session(),
        };
        let asides = match sight {
            Some(sight) => {
                let told = self.told(sight);
                [
                    told.model_note(),
                    told.doubt_note(),
                    told.ahead_note(),
                    told.guess_note(),
                ]
                .concat()
            }
            None => say::aside(&self.settings.model_note),
        };
        let settings = &self.settings;
        Verdict {
            status,
            model: settings.model.clone(),
            auto_model: settings.auto,
            cap: settings.cap.text().map(str::to_owned),
            margin: settings.margin,
            eta: settings.eta,
            window: settings.window.clone(),
            headroom: settings.headroom.fixed(),
            trip: None,
            resets_in: None,
            go_until: None,
            accounts: sight.map_or(String::new(), |sight| sight.accounts().join(",")),
            account_flag: settings.account.clone(),
            login: login.map_or(String::new(), |login| login.account),
            follows_login: self.follows_login(&session),
            switch: "",
            new_session: status == "paused" && self.is_new(&session),
            from_before: false,
            note: format!("{note}{asides}"),
            room_file: (status == "paused")
                .then(|| self.known.room_file())
                .flatten(),
            for_spare: (self.listed == Some(true)).then(|| self.for_spare()),
        }
    }

    /// Others may be writing, each for a moment, or gating again for a few seconds. A
    /// verdict that is late is better than none, so after a second it goes in without
    /// the lock. One that is about an earlier moment than one written since this began is not
    /// ([`StateFile::write`]). `judged` is the moment it is about: the one this began at, where
    /// the limits could not be read.
    fn write(&mut self, verdict: &Verdict, judged: Option<UtcMs>) {
        const TRIES: usize = 50;
        // As a daemon that is slow to come to it, for a test.
        let late = crate::open::trial("WRITE_LATE_MS").and_then(|ms| ms.parse().ok());
        if let Some(ms) = late.filter(|_| runs_for_another()) {
            pacer_ports::Clock::sleep(
                &pacer_platform_native::SystemClock,
                std::time::Duration::from_millis(ms),
            );
        }
        let mut lock = self.file.lock();
        if !self.has_lock {
            for _ in 0..TRIES {
                if lock.acquire() != Locked::Anothers {
                    break;
                }
                self.io.sleep(0.02);
            }
        }
        // Whoever asked a daemon for this went away, and runs it again by itself: this one
        // would come late, after that one's verdict. And one that is still there may have
        // waited long enough for another to be written meanwhile, of a later moment: a daemon
        // keeps that (`StateFile::write`). The whole program writes as the Mac app's does.
        if !self.io.is_heard() {
            return;
        }
        let since = self.began.as_ref().map(|(at, began)| Since {
            judged: judged.unwrap_or(*at),
            began,
        });
        if !self.file.write(verdict, self.io.now(), since) {
            let path = self.file.path.display();
            let line = format!(
                "pace: {path} could not be written, so `pacer status` will not see this verdict."
            );
            self.err(&line);
        }
    }

    // What goes to the terminal.

    fn out(&mut self, line: &str) {
        if !self.muted {
            self.io.out(&format!("{line}\n"));
        }
    }

    fn err(&mut self, line: &str) {
        self.io.err(&format!("{line}\n"));
    }

    /// Why there is no answer. Someone has to set something right, or work goes on
    /// without a gate.
    fn tell(&mut self, trouble: &Trouble) {
        if trouble.is_for_the_user() {
            self.err(&trouble.words);
        } else {
            self.out(&trouble.words);
        }
    }
}

/// The note of a gate that had no answer.
fn not_gating(why: &str) -> String {
    format!("not gating ({why})")
}

fn exit_of(trouble: &Trouble) -> Exit {
    if trouble.is_for_the_user() {
        NOT_SET_UP
    } else {
        NO_PACER
    }
}

#[cfg(test)]
mod tests;
