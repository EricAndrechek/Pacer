//! Taking in what is new: at once when the system says that something changed, and now
//! and then by looking at everything, as the system can miss a change.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pacer_api::{Reading, source_name};
use pacer_domain::{Fact, UtcMs};
use pacer_engine::{Engine, Freshness, Progress, SourceReport, State, Work};
use pacer_ports::{Batch, PlatformError, Portion, Provider, Wake, WatchGuard, Watcher, WriterRole};

use crate::bell::MOST_PUSHED;
use crate::hub::Hub;

mod missed;

use missed::Gathered;

/// After a first change, for those that come with it: an agent writes several lines for
/// one answer. Not while a command waits for it.
const GATHER: i64 = 200;

/// From one time that changes are taken in to the next, while agents write all the time.
/// Most of what is written to the disk each time is the same dozen pages, whether one line
/// came or fifty. Nobody waits for it: a command has what is new taken in at once
/// ([`crate::bell::Bell::hurry`]).
const APART: i64 = 5 * SECOND;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;

/// A look at everything comes again after this many times as long as it took. So what
/// costs little is looked at often, and no history is so long that looking for nothing
/// costs more than a thousandth of the time.
const WATCHED: i64 = 1000;
/// Where looking is the only way to see anything.
const UNWATCHED: i64 = 100;

/// Whether there is something to read now, where there was nothing: somebody may be setting
/// Pacer up at this moment, or has just begun to use an agent, and waits for a first number.
const ASK_AGAIN: i64 = 5 * SECOND;
/// Why there is nothing can change too, as when a folder is there that nobody may open.
const SAY_AGAIN: i64 = 5 * MINUTE;

/// When the store did not take something, as on a full disk.
const TRY_AGAIN: i64 = 30 * SECOND;

/// For folders nobody has looked at, each time. The rest is for the next.
const LOOKING: Duration = Duration::from_secs(2);

/// Between two looks at folders nobody has looked at, when nothing is heard meanwhile. The
/// look is only made when the wait ends, so without this it came at the next look at
/// everything, or when something was heard: on a Linux disk that is every few seconds, and
/// on a Mac, where the system says less, 38 folders were still unlooked at after 5 minutes
/// (2026-12-24, Core (macOS)).
const FOLDERS_APART: Duration = Duration::from_millis(250);

/// What a command is taking in at this moment is in the store when it is done.
const PATIENCE: Duration = Duration::from_millis(300);

/// What there is to take in, and with what.
pub struct Follow<'a> {
    pub engine: Engine<'a>,
    pub agents: &'a [Provider],
    pub watcher: &'a dyn Watcher,
    /// Called before anything is taken in, by whoever takes it in: for what may only change
    /// between two times, such as the prices.
    pub before: &'a dyn Fn(),
    /// And after that, with what became of it.
    pub after: &'a dyn Fn(&Freshness),
}

/// Goes on until [`Hub::stop`].
pub fn follow(with: &Follow, hub: &Arc<Hub>) {
    let mut following = Following::new(with, hub);
    let bell = &hub.bell;
    loop {
        following.do_what_is_wanted();
        following.look();
        let until_due = duration(following.due().0.saturating_sub(following.now().0));
        bell.wait(match following.folders_left > 0 {
            true => until_due.min(FOLDERS_APART),
            false => until_due,
        });
        if bell.is_stopping() {
            // What was sent is sent once. A file is still there the next time.
            following.take_changes();
            return;
        }
        if bell.is_pausing() {
            continue;
        }
        if bell.waiting_since().is_some() {
            let apart = following.earliest.0.saturating_sub(following.now().0);
            bell.gather(duration(apart.clamp(GATHER, APART)));
            following.take_changes();
        } else if following.folders_left > 0 {
            following.look_at_folders();
        }
    }
}

struct Following<'a> {
    with: &'a Follow<'a>,
    hub: &'a Arc<Hub>,
    sources: Vec<Source>,
    /// What agents sent, until it is stored.
    pushed: Vec<Fact>,
    /// What nobody understood of that.
    missed: Gathered,
    /// The store does not take anything. Said once.
    trouble: bool,
    /// Nobody has looked at these yet. Commands come in between.
    folders_left: usize,
    /// When changes may be taken in again ([`APART`]).
    earliest: UtcMs,
}

struct Source {
    /// For the log.
    name: String,
    /// The agent with this source and no other.
    alone: [Provider; 1],
    watched: Option<(Vec<PathBuf>, WatchGuard)>,
    /// Everything that was there at the last look is in the store. What could not be read
    /// was not, and a command finds out and says so by looking for itself.
    complete: bool,
    /// All of it was looked at once.
    was_read: bool,
    /// The last look found that there is nothing yet. Until then another one finds the same,
    /// unless there is.
    empty_until: UtcMs,
    /// When to look at everything again.
    due: UtcMs,
    /// What was last said about it, so that it is said once.
    said: Option<String>,
}

impl<'a> Following<'a> {
    fn new(with: &'a Follow<'a>, hub: &'a Arc<Hub>) -> Self {
        let sources = with.agents.iter().flat_map(|agent| {
            let sources = agent.sources.iter();
            sources.map(|source| Source {
                name: format!("{}/{}", agent.id.as_str(), source.id().as_str()),
                alone: [Provider {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    sources: vec![source.clone()],
                    pushed: vec![],
                }],
                watched: None,
                complete: false,
                was_read: false,
                empty_until: UtcMs(i64::MIN),
                due: UtcMs(i64::MIN),
                said: None,
            })
        });
        Self {
            with,
            hub,
            sources: sources.collect(),
            pushed: vec![],
            missed: Gathered::default(),
            trouble: false,
            folders_left: 0,
            earliest: UtcMs(i64::MIN),
        }
    }

    fn now(&self) -> UtcMs {
        self.hub.clock().now()
    }

    fn due(&self) -> UtcMs {
        let due = self.sources.iter().map(|source| source.due).min();
        due.unwrap_or(UtcMs(i64::MAX))
    }

    /// Only one thread writes, so what people set up is written here too, before all else.
    fn do_what_is_wanted(&self) {
        for wanted in self.hub.bell.take_wanted() {
            // Each writes, and tells what it wrote, or nothing if it could not.
            let _writing = self.hub.writes();
            wanted(&self.with.engine, self.hub);
        }
    }

    /// Looks at everything of the sources for which it is time. A long history goes on later
    /// from where it was when something that may not wait is heard: that is taken in first.
    fn look(&mut self) {
        for nth in 0..self.sources.len() {
            let began = self.now();
            if self.sources[nth].due > began || self.hub.bell.is_pausing() {
                continue;
            }
            // First watched and then looked at, or what changes in between is missed.
            let is_there = self.watch(nth);
            let source = &mut self.sources[nth];
            if !is_there && source.empty_until > began {
                source.due = UtcMs(began.0 + ASK_AGAIN);
                continue;
            }
            let hub = self.hub;
            let writing = hub.writes();
            let alone = &self.sources[nth].alone;
            // What is the only copy is never much, and goes in with the rest.
            let may_yield = !alone[0].sources[0].is_only_copy();
            let fresh = self.take_in(alone, None, may_yield);
            let is_complete = fresh.state == State::CaughtUp && is_whole(&fresh);
            let took = self.now().0 - began.0;
            let now = self.now();
            let source = &mut self.sources[nth];
            // The first look at a long history does not tell what the others take.
            let took = if source.complete { took } else { 0 };
            source.complete = is_complete;
            source.was_read |= fresh.state == State::CaughtUp;
            let is_empty = !is_there && fresh.state == State::CaughtUp;
            source.empty_until = UtcMs(if is_empty { now.0 + SAY_AGAIN } else { now.0 });
            source.due = UtcMs(now.0 + source.next_look(&fresh.state, took));
            self.tell(&fresh);
            drop(writing);
            if fresh.state == State::Stopped && !self.hub.bell.is_pausing() {
                return;
            }
        }
        if self.sources.iter().all(|source| source.was_read) {
            self.hub.has_read_all();
        }
    }

    fn take_changes(&mut self) {
        let heard = self.hub.bell.take();
        let now = self.now();
        self.earliest = UtcMs(now.0 + APART);
        for (nth, why) in heard.lost {
            let source = &mut self.sources[nth];
            source.watched = None;
            source.due = now;
            source.say(self.hub, &why);
        }
        if heard.too_much {
            for source in &mut self.sources {
                source.complete = false;
                source.due = now;
            }
        }
        self.pushed.extend(heard.pushed);
        // With a full disk it would grow for as long as that lasts.
        let lost = self.pushed.len().saturating_sub(MOST_PUSHED);
        self.pushed.truncate(MOST_PUSHED);
        self.hub.dropped(lost as u64);
        let has_missed = !heard.missed.is_empty();
        self.missed.add(now, heard.missed);
        if heard.changed.is_empty() && self.pushed.is_empty() && !has_missed && !heard.again {
            return;
        }
        let changed: Vec<_> = heard.changed.into_iter().collect();
        let hub = self.hub;
        let _writing = hub.writes();
        let fresh = self.take_in(self.with.agents, Some(&changed), false);
        match fresh.state {
            // It may have looked before this changed, or not have come to it.
            State::OtherCommand | State::Daemon | State::Stopped => {
                // Of any source: some may be the only copy.
                self.hub.bell.ring(0, true, Ok(&changed));
                self.hub.bell.again();
            }
            State::NotStored(_) => {
                for source in &mut self.sources {
                    source.complete = false;
                    source.due = source.due.min(UtcMs(now.0 + TRY_AGAIN));
                }
            }
            State::CaughtUp if !is_whole(&fresh) => {
                for source in &mut self.sources {
                    source.complete &= !fresh.sources.iter().any(|it| source.is_in_need(it));
                }
            }
            State::CaughtUp => {}
        }
        self.tell(&fresh);
    }

    fn look_at_folders(&mut self) {
        let hub = self.hub;
        let _writing = hub.writes();
        let fresh = self.take_in(self.with.agents, Some(&[]), false);
        if matches!(fresh.state, State::NotStored(_)) {
            self.folders_left = 0; // until something else is stored again
        }
        self.tell(&fresh);
    }

    /// `may_yield`: it stops between two batches for what may not wait, once changes may be
    /// taken in again. Read is still stored, and the rest comes after.
    fn take_in(
        &self,
        agents: &[Provider],
        changed: Option<&[PathBuf]>,
        may_yield: bool,
    ) -> Freshness {
        (self.with.before)();
        let bell = &self.hub.bell;
        let yielding = AtomicBool::new(false);
        let pushed = Batch {
            facts: self.pushed.clone(),
            gaps: self.missed.to_store(),
            // Nobody sends it again.
            only_copy: true,
            ..Batch::default()
        };
        let is_any = !pushed.facts.is_empty() || !pushed.gaps.is_empty();
        let work = Work {
            agents,
            writer: WriterRole::Daemon,
            changed,
            pushed: if is_any { &[pushed] } else { &[] },
            patience: PATIENCE,
            looking: LOOKING,
            stopping: match may_yield {
                true => &yielding,
                false => bell.pausing(),
            },
        };
        let fresh = self.with.engine.catch_up(&work, &mut |progress| {
            let is_due = || self.now() >= self.earliest && bell.may_not_wait();
            if may_yield && (bell.is_pausing() || is_due()) {
                yielding.store(true, Ordering::Relaxed);
            }
            if let Progress::Reading {
                files: Some(Portion { files, of }),
                ..
            } = progress
            {
                self.hub.is_reading(Reading { files, of });
            }
        });
        (self.with.after)(&fresh);
        fresh
    }

    /// Tells whoever answers, and the log.
    fn tell(&mut self, fresh: &Freshness) {
        if let State::NotStored(why) = &fresh.state {
            if !self.trouble {
                self.hub
                    .say(&format!("Nothing new is stored at the moment: {why}."));
            }
            self.trouble = true;
        } else if fresh.state == State::CaughtUp {
            self.pushed.clear();
            self.missed.is_stored();
            self.folders_left = fresh.folders_left;
            if self.trouble {
                self.hub.say("What is new is stored again.");
            }
            self.trouble = false;
        }
        let up_to_date = self.sources.iter().filter_map(Source::up_to_date);
        self.hub
            .hear(fresh, up_to_date.collect(), self.folders_left);
    }

    /// Watches what the source says to watch, if it is not watched yet. Returns whether there
    /// is anything.
    fn watch(&mut self, nth: usize) -> bool {
        let source = &mut self.sources[nth];
        let Wake::Changes(roots) = source.alone[0].sources[0].wake() else {
            source.watched = None;
            return false;
        };
        if source
            .watched
            .as_ref()
            .is_some_and(|(watched, _)| *watched == roots)
        {
            return true;
        }
        // What was watched until now first lets go: there may be few to be had.
        source.watched = None;
        let bell = self.hub.bell.clone();
        let only_copy = source.alone[0].sources[0].is_only_copy();
        let ring = Box::new(move |change: Result<&[PathBuf], PlatformError>| {
            bell.ring(nth, only_copy, change);
        });
        match self.with.watcher.watch(&roots, ring) {
            Ok(guard) => {
                source.watched = Some((roots, guard));
                source.said = None;
            }
            Err(why) => source.say(self.hub, &why),
        }
        true
    }
}

/// Whether it could read all there was to read.
fn is_whole(fresh: &Freshness) -> bool {
    !fresh.sources.iter().any(has_left_something)
}

fn has_left_something(source: &SourceReport) -> bool {
    let pass = source.outcome.as_ref();
    pass.map_or(true, |pass| pass.unread > 0 || pass.newer > 0)
}

impl Source {
    /// Whether `report` is of this one, and not all of it could be read.
    fn is_in_need(&self, report: &SourceReport) -> bool {
        let [agent] = &self.alone;
        let is_this = agent.id == report.provider && agent.sources[0].id() == report.source;
        is_this && has_left_something(report)
    }

    /// Its name in [`About::up_to_date`](pacer_api::About::up_to_date), if it is.
    fn up_to_date(&self) -> Option<String> {
        let (roots, _) = self.watched.as_ref().filter(|_| self.complete)?;
        let [agent] = &self.alone;
        Some(source_name(&agent.id, &agent.sources[0].id(), roots))
    }

    /// In how many milliseconds to look at everything again.
    fn next_look(&self, state: &State, took: i64) -> i64 {
        match state {
            State::OtherCommand | State::Daemon => return SECOND,
            State::NotStored(_) => return TRY_AGAIN,
            State::Stopped => return 0,
            State::CaughtUp => {}
        }
        if self.watched.is_some() {
            return (took * WATCHED).clamp(2 * MINUTE, 30 * MINUTE);
        }
        match self.alone[0].sources[0].wake() {
            Wake::NotYet => ASK_AGAIN,
            Wake::Changes(_) => (took * UNWATCHED).clamp(5 * SECOND, 5 * MINUTE),
        }
    }

    fn say(&mut self, hub: &Hub, why: &PlatformError) {
        let why = format!(
            "{} cannot be watched ({why}), so it is looked at now and then, and what is new shows \
             later.",
            self.name
        );
        if self.said.as_ref() != Some(&why) {
            hub.say(&why);
            self.said = Some(why);
        }
    }
}

fn duration(ms: i64) -> Duration {
    Duration::from_millis(ms.try_into().unwrap_or(0))
}

#[cfg(test)]
mod tests;
