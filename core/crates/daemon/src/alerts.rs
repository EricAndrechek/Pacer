//! Tells whoever is at this computer that a limit fills or was reset, what a day cost and that
//! a login ends, as far as they want to know (`core/docs/settings.md`, "Alerts"). What there is to say and
//! what was said already is [`pacer_alerts`]'s; here it gets its facts, and its memory a
//! place in the store.

use std::cell::Cell;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use pacer_alerts::{Facts, Limit, Login, Memory, Say, Wants, judge, next_login};
use pacer_api::Changed;
use pacer_domain::{Day, UtcMs};
use pacer_engine::settings_here;
use pacer_ports::{Notifier, Permission, Pressed, Revision, StoreError, StoreResult, WriterRole};

use crate::answers::Answers;
use crate::hub::{Hub, TO_SET, Times};

/// Whose memory it is in the store.
const PART: &str = "alerts";

/// It looks at the clock this often, as one that was set for a moment does not run while the
/// computer sleeps.
const AT_LEAST_EVERY: Duration = Duration::from_secs(15 * 60);

/// When the store had no answer.
const TRY_AGAIN: Duration = Duration::from_secs(60);

/// Where limits stand is written down this often when there was nothing to say. Of a memory
/// that is a little behind nothing is said twice.
const WRITTEN_EVERY_MS: i64 = 10 * 60 * 1000;

const HOUR_MS: i64 = 60 * 60 * 1000;

/// With what it tells somebody.
pub struct Alerting {
    pub notifier: Arc<dyn Notifier>,
    /// Somebody wants to see more. It must not take long.
    pub open: Box<dyn Fn() + Send + Sync>,
    /// It looks no sooner than this after the last time.
    pub every: Duration,
}

/// Says what there is to say whenever something changed, on a thread of its own, for as long
/// as the process runs. With alerts off it says nothing, and not afterwards either.
pub fn say_alerts(with: Alerting, hub: &Arc<Hub>) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name(PART.to_owned());
    thread.spawn(move || {
        let every = with.every;
        let mut telling = Telling::new(with, &hub);
        while !hub.bell.is_stopping() {
            // Before looking: what comes while it looks is for the next time.
            let times = hub.times();
            let (news, forecasts, logins) = (hub.news(), times.forecasts, times.logins);
            telling.forecasts = forecasts;
            let most = telling.look();
            hub.bell.pause(every);
            // A live estimate moves between the changes of the store, and so do logins.
            let estimates = telling.wants.estimates();
            let is_old = |now: Times| {
                let is_same = now.news == news && now.logins == logins;
                is_same && (!estimates || now.forecasts == forecasts)
            };
            hub.wait_while(most, is_old);
        }
    })?;
    Ok(())
}

struct Telling {
    with: Alerting,
    hub: Arc<Hub>,
    /// Also for whoever presses a button of a notice.
    memory: Arc<Mutex<Memory>>,
    wants: Wants,
    /// All up to this was judged. `None` where everything is to be looked at.
    seen: Option<Revision>,
    /// What is in the store of the memory, and since when. `None` until it was asked.
    written: Option<(Memory, UtcMs)>,
    /// For which hour it was counted last what was spent.
    counted: Option<(Day, u8)>,
    is_listening: bool,
    /// What was last said in the log, so that it is said once.
    said: Option<String>,
    /// Of [`Times::forecasts`]: what was judged last, and what is to be.
    judged_forecasts: Option<u64>,
    forecasts: u64,
}

/// It is over, or there is nothing to go by yet.
struct NotNow;

impl Telling {
    fn new(with: Alerting, hub: &Arc<Hub>) -> Self {
        Self {
            with,
            hub: Arc::clone(hub),
            memory: Arc::default(),
            wants: Wants::default(),
            seen: None,
            written: None,
            counted: None,
            is_listening: false,
            said: None,
            judged_forecasts: None,
            forecasts: 0,
        }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Says what there is to say, and in how much time to look again at the latest.
    fn look(&mut self) -> Duration {
        let now = self.hub.clock().now();
        match self.told(now) {
            Ok(Some(next)) => {
                let wait = u64::try_from(next.0 - now.0).unwrap_or(0);
                AT_LEAST_EVERY.min(Duration::from_millis(wait))
            }
            Ok(None) => AT_LEAST_EVERY,
            Err(NotNow) => TRY_AGAIN,
        }
    }

    /// The next moment at which there is something to do though nothing changed.
    fn told(&mut self, now: UtcMs) -> Result<Option<UtcMs>, NotNow> {
        let changes = self.hub.changes_since(self.seen);
        let has_changed = |topics: &[Changed]| changes.topics.iter().any(|it| topics.contains(it));
        if self.written.is_none() {
            let memory = self.recall()?;
            *self.memory() = memory.clone();
            self.written = Some((memory, now));
        }
        if has_changed(&[Changed::Settings]) {
            let read = self.hub.ask(|answers| {
                let settings = settings_here(answers.store)?;
                Ok(Wants::read(settings))
            });
            self.wants = read.map_err(|_| self.again())?;
        }
        if !self.wants.is_on() {
            self.be_silent(now)?;
            self.seen = Some(Revision(changes.revision));
            return Ok(None);
        }
        if !self.is_listening {
            self.listen();
        }
        // What is read of the time before is no news, and what it comes to is not known yet.
        if !self.hub.read_all() {
            return Err(self.again());
        }
        let estimated = self.wants.estimates() && self.judged_forecasts != Some(self.forecasts);
        let limits = has_changed(LIMITS) || estimated;
        let judged = self.judge(now, limits, has_changed(SPENT));
        let (say, next) = judged.map_err(|_| self.again())?;
        self.seen = Some(Revision(changes.revision));
        self.judged_forecasts = Some(self.forecasts);
        // First, so that nothing is said twice, whatever happens next.
        self.write_down(now)?;
        let permission = self.with.notifier.permission();
        self.hub.notices(Some(word(&permission)));
        self.say(say);
        Ok(next)
    }

    /// Everything is looked at the next time.
    fn again(&mut self) -> NotNow {
        self.seen = None;
        NotNow
    }

    fn judge(&mut self, now: UtcMs, limits: bool, spent: bool) -> Result<(Say, Option<UtcMs>), ()> {
        let mut memory = self.memory().clone();
        let (wants, counted) = (&self.wants, self.counted);
        let judged = self.hub.ask(|answers| {
            let minute = answers.zone.minute_of_day(now);
            let (today, hour) = (answers.zone.day_of(now), (minute / 60) as u8);
            let limits = match limits {
                true => answers.limits_to_judge(wants, &memory)?,
                false => vec![],
            };
            let is_due = spent || counted != Some((today, hour));
            let spent = match is_due && wants.needs_spent(hour, &memory) {
                true => Some(answers.spent_to_judge(wants, hour)?),
                false => None,
            };
            let logins = answers.logins_to_judge()?;
            let trouble = Cell::new(None);
            let say = judge(
                &Facts {
                    now,
                    today,
                    hour,
                    limits: &limits,
                    spent: spent.as_ref(),
                    elsewhere: &|limit: &Limit, time: Range<UtcMs>| {
                        let others = answers.limits_elsewhere(limit, &time);
                        others.unwrap_or_else(|error| {
                            trouble.set(Some(error));
                            vec![]
                        })
                    },
                    logins: logins.as_deref(),
                },
                wants,
                &mut memory,
            );
            if let Some(error) = trouble.take() {
                return Err(error.into());
            }
            let next = next_moment(answers, wants, &memory, minute, logins.as_deref());
            Ok((say, next, (today, hour)))
        });
        // Without an answer the log says why, and the memory stays as it was.
        let (say, next, counted) = judged.map_err(drop)?;
        self.counted = Some(counted);
        *self.memory() = memory;
        Ok((say, next))
    }

    fn say(&mut self, say: Say) {
        let notifier = &self.with.notifier;
        let mut trouble = None;
        for id in &say.withdraw {
            trouble = notifier.withdraw(id).err().or(trouble);
        }
        for notice in &say.post {
            trouble = notifier.post(notice).err().or(trouble);
        }
        for name in say.unmute {
            drop(self.hub.want_set(name, None)); // the log says if not
        }
        match trouble {
            Some(error) => self.complain(format!("A notice is not shown: {error}.")),
            None if !say.post.is_empty() => self.said = None,
            None => {}
        }
    }

    /// Takes away what can still be seen and forgets all of it: somebody who wants to be told
    /// again later does not want to hear of the time between.
    fn be_silent(&mut self, now: UtcMs) -> Result<(), NotNow> {
        self.counted = None;
        self.hub.notices(None);
        let memory = std::mem::take(&mut *self.memory());
        for id in memory.showing() {
            let _ = self.with.notifier.withdraw(&id);
        }
        self.write_down(now)
    }

    fn listen(&mut self) {
        let (hub, memory) = (Arc::clone(&self.hub), Arc::clone(&self.memory));
        let open = std::mem::replace(&mut self.with.open, Box::new(|| {}));
        self.with.notifier.listen(Box::new(move |pressed, id| {
            if pressed == Pressed::Open {
                return open();
            }
            let memory = memory.lock().unwrap_or_else(PoisonError::into_inner);
            let mute = memory.mute(id, hub.clock().now());
            drop(memory);
            if let Some((name, until)) = mute {
                // Nobody waits for it: this is a thread of the system's.
                drop(hub.want_set(name, Some(until.0.into())));
            }
        }));
        self.is_listening = true;
    }

    fn recall(&mut self) -> Result<Memory, NotNow> {
        let recalled = self.hub.want(|engine, hub| {
            let stopping = hub.bell.stopping();
            engine.recall(PART, WriterRole::Daemon, TO_SET, stopping)
        });
        let recalled = self.done(recalled.recv())?;
        Ok(recalled.map_or_else(Memory::default, |bytes| Memory::read(&bytes)))
    }

    /// Where what was said changed, or else now and then.
    fn write_down(&mut self, now: UtcMs) -> Result<(), NotNow> {
        let memory = self.memory().clone();
        let is_written = self.written.as_ref().is_some_and(|(written, at)| {
            let is_recent = (0..WRITTEN_EVERY_MS).contains(&(now.0 - at.0));
            *written == memory || is_recent && written.has_told_as(&memory)
        });
        if is_written {
            return Ok(());
        }
        let bytes = (memory != Memory::default()).then(|| memory.bytes());
        let written = self.hub.want(move |engine, hub| {
            let stopping = hub.bell.stopping();
            let news = engine.remember(PART, bytes, WriterRole::Daemon, TO_SET, stopping)?;
            hub.announce(&news);
            Ok(())
        });
        match written.recv() {
            Ok(Ok(())) => self.written = Some((memory, now)),
            // It is said all the same, and written down the next time.
            Ok(Err(error)) => self.complain(not_kept(&error)),
            Err(_) => return Err(NotNow),
        }
        Ok(())
    }

    fn done<T, E>(&mut self, came: Result<StoreResult<T>, E>) -> Result<T, NotNow> {
        came.map_err(|_| NotNow)?.map_err(|error| {
            self.complain(not_kept(&error));
            NotNow
        })
    }

    fn complain(&mut self, sentence: String) {
        if self.said.as_ref() != Some(&sentence) {
            self.hub.say(&sentence);
            self.said = Some(sentence);
        }
    }
}

const LIMITS: &[Changed] = &[Changed::Limits, Changed::Accounts, Changed::Settings];
const SPENT: &[Changed] = &[
    Changed::Usage,
    Changed::Accounts,
    Changed::Projects,
    Changed::Settings,
];

fn not_kept(error: &StoreError) -> String {
    format!("What was said of limits and costs cannot be kept: {error}.")
}

/// As [`pacer_api::About::notices`] has it.
fn word<E>(permission: &Result<Permission, E>) -> &'static str {
    match permission {
        Ok(Permission::Granted) => "shown",
        Ok(Permission::Denied) => "refused",
        Ok(Permission::NotAsked) => "not_asked",
        Err(_) => "nowhere",
    }
}

/// When a notice is not true any more, the day is to be summed up, or a login comes to a day
/// before its end. `minute` is that of the day.
fn next_moment(
    answers: &Answers,
    wants: &Wants,
    memory: &Memory,
    minute: i64,
    logins: Option<&[Login]>,
) -> Option<UtcMs> {
    let summary = wants.summary_hour().map(|hour| i64::from(hour) * 60);
    let summary = summary.filter(|at| *at > minute);
    // The clock can be changed until then, which is found out when it wakes.
    let summary = summary.map(|at| UtcMs(answers.now.0 + (at - minute) * HOUR_MS / 60));
    let login = logins.and_then(|logins| next_login(logins, answers.now));
    let all = memory.next_over().into_iter().chain(summary).chain(login);
    all.min()
}

#[cfg(test)]
mod tests;
