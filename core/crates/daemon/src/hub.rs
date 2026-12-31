//! What the thread that takes things in and those that answer have in common.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use pacer_api::{
    About, Changed, Changes, Import, Moment, Port, Reading, SCHEMA_VERSION, SettingsFile, Snapshot,
    StoreNow, Telemetry, Transcripts, WindowNames, seconds_between,
};
use pacer_domain::settings::SettingName;
use pacer_domain::{Fact, LimitReading, LoginEnd, Switcher, UtcMs, Zone};
use pacer_engine::{self as engine, Current, Engine, Freshness, News};
use pacer_ports::{
    Clock, Forecasts, Revision, SpendForecasts, Store, StoreError, StoreResult, Topic, WriterRole,
};
use serde_json::Value;

use crate::answers::{Answers, Programs};
use crate::bell::Bell;
#[cfg(unix)]
use crate::commands::{Commands, Running};
use crate::keep::{Keep, Midnights, Writing};
use crate::looks::{Lobby, Looks};
use crate::online::LimitsOnline;
use crate::reports::{self, Reports};
use crate::routes::{self, Refused, Reply};
use crate::token::TokenFile;
use crate::tokens::TokenDesk;

/// A snapshot is made again after this long, for what changes with the time alone: how
/// fast a limit fills is about the last minutes.
const FRESH_MS: i64 = 60 * 1000;

/// For what was just written to be in the store, before a command is told that it may
/// answer from that. A command that hears nothing in this time looks for itself.
const HURRY: Duration = Duration::from_millis(100);

/// Somebody waits for what they set, and a command that writes is soon done.
pub(crate) const TO_SET: Duration = Duration::from_secs(10);

/// For [`crate::keep_port`] to do as a setting says. Longer than that takes, also where the
/// old door has to be closed first.
const FOLLOWING: Duration = Duration::from_secs(4);

/// What the daemon is made of.
pub struct Parts {
    pub store: Arc<dyn Store>,
    pub clock: Arc<dyn Clock>,
    /// The zone this computer is in, right until a day after the time given.
    pub zone: Box<dyn Fn(UtcMs) -> Zone + Send + Sync>,
    pub names: WindowNames,
    /// What it says of itself at `/`.
    pub about: About,
    /// Of the API's port.
    pub token: TokenFile,
    /// Asks the program that switches between accounts.
    pub switcher: AskSwitcher,
    /// Writes a sentence to the log.
    pub say: Box<dyn Fn(&str) + Send + Sync>,
}

/// In a few files of its own, so only for who lists the accounts.
pub type AskSwitcher = Box<dyn Fn() -> Switcher + Send + Sync>;

/// Looks at them, and at what takes longer only once everything is read: until then it is asked
/// every second.
pub type LookOnDisk = Box<dyn Fn(bool) -> OnDisk + Send + Sync>;

/// What only files say, for `/v1/store`.
#[derive(Debug, Default)]
pub struct OnDisk {
    /// The data folder, where the store is.
    pub folder: Option<String>,
    /// The store with what belongs to it.
    pub bytes: u64,
    pub transcripts: Option<Transcripts>,
    pub import: Option<Import>,
}

pub struct Hub {
    parts: Parts,
    pub bell: Bell,
    keep: Keep,
    state: Mutex<State>,
    told: Condvar,
    snapshot: Mutex<Option<Kept>>,
    on_disk: OnceLock<LookOnDisk>,
    tokens: OnceLock<Box<dyn TokenDesk>>,
    /// What tells Pacer's makers, where there is that.
    reports: OnceLock<Box<dyn Reports>>,
    /// Held for each other answer. One takes a few milliseconds, and the store keeps
    /// megabytes for each that reads at the same time.
    asking: Turn,
    /// Who answers `/v1/look`, where the program gave one.
    looks: OnceLock<Box<dyn Looks>>,
    /// Those that wait there for news.
    lobby: Lobby,
    /// Who runs a command that a small program hands on (`/v1/run`), where the program gave one.
    #[cfg(unix)]
    commands: OnceLock<Box<dyn Commands>>,
    /// How many of them run now.
    #[cfg(unix)]
    running: Running,
    /// This, for a thread that is started from an answer and stays.
    me: Weak<Hub>,
}

/// How often there was something to tell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Times {
    /// Of what answers can be different about.
    pub news: u64,
    /// The widgets' file was written. Never where nobody asked for one.
    pub widgets: u64,
    /// Something else is in the way of asking for limits, or nothing is now.
    pub online: u64,
    /// Another door, another token, or no door any more.
    pub port: u64,
    /// Another program uses an account, or one stopped: what `clients` of `/v1/accounts`
    /// says. A program stops by the clock, and so of no revision.
    pub programs: u64,
    /// What forecasts go by was worked out, where somebody asked for one before it was.
    pub forecasts: u64,
    /// The same of today's spend.
    pub spend: u64,
    /// When a login ends, how it is renewed, or whether an account is signed out is
    /// different: what `/v1/accounts` says of logins, which is of no revision.
    pub logins: u64,
    /// Something in the settings file's folder changed, which may be the file.
    pub touched: u64,
    /// What the settings file has that cannot be used is different, or where it is.
    pub file: u64,
    /// Somebody began to wait at `/v1/look`.
    pub looks: u64,
}

#[derive(Default)]
struct State {
    times: Times,
    /// Up to which every change is in `changed`, and since when: from before that, or from
    /// another process that wrote, nobody knows what it was.
    revision: Revision,
    known_from: Revision,
    /// When each changed last.
    changed: BTreeMap<Changed, Revision>,
    up_to_date: Vec<String>,
    folders_left: usize,
    /// Everything that was there when this daemon began was looked at.
    read_all: bool,
    /// Until then.
    reading: Option<Reading>,
    telemetry: Option<Telemetry>,
    online: Arc<LimitsOnline>,
    /// As whoever asks for limits said them last. `None` until then, and while limits are off.
    logins: Option<Arc<Vec<LoginEnd>>>,
    said_again: Arc<Vec<LimitReading>>,
    notices: Option<Cow<'static, str>>,
    /// Where the API answers, or why it does not, and up to which revision the setting was
    /// followed.
    port: Port,
    port_of: Revision,
    /// As they were last told, and when they are to be looked at again by the clock.
    programs: Option<Programs>,
    /// How it stands with the settings file, where there is one.
    settings_file: Option<SettingsFile>,
    /// The file that paused sessions wait on, while it is kept as it should be.
    room_file: Option<String>,
}

/// Everybody's snapshot, and for how long it is right.
#[derive(Clone)]
struct Kept {
    of: Revision,
    /// As [`Keep::told`] had it: one made between a commit and its news lacks part of it.
    told: Revision,
    said_again: Arc<Vec<LimitReading>>,
    /// Of [`Times::forecasts`]: a live estimate moves without the store.
    forecasts: u64,
    made: UtcMs,
    until: UtcMs,
    now: Now,
}

/// How things are now.
#[derive(Clone)]
pub struct Now {
    pub snapshot: Snapshot,
    pub account: Option<Current>,
}

fn changed_by(news: &News) -> impl Iterator<Item = Changed> {
    let topics = news.topics.iter().flat_map(|topic| match topic {
        Topic::Usage => &[Changed::Usage][..],
        Topic::Sessions => &[Changed::Sessions],
        Topic::Limits => &[Changed::Limits],
        Topic::Accounts => &[Changed::Accounts],
        // A project of another machine can be called by that one's name.
        Topic::Machines => &[Changed::Projects],
        // Somebody may have said that two projects are one, or what they call an account.
        Topic::Settings => &[Changed::Settings, Changed::Projects, Changed::Accounts],
        Topic::Gaps => &[Changed::Gaps],
        // Every request names its folder. It is news once that was looked at.
        Topic::Folders => &[],
        // In no answer.
        Topic::Errors => &[],
    });
    let topics = topics.copied();
    topics.chain((news.looked > 0).then_some(Changed::Projects))
}

/// One at a time, as a lock is, that can also be waited for no longer than so long.
#[derive(Debug, Default)]
struct Turn {
    is_taken: Mutex<bool>,
    free: Condvar,
}

/// Somebody's turn, until this is dropped.
struct Taken<'a>(&'a Turn);

impl Turn {
    fn take(&self) -> Taken<'_> {
        let is_taken = self.free.wait_while(self.is_taken(), |taken| *taken);
        *is_taken.unwrap_or_else(PoisonError::into_inner) = true;
        Taken(self)
    }

    /// `None` when it is not free by then.
    #[cfg(unix)]
    fn take_within(&self, longest: Duration) -> Option<Taken<'_>> {
        let waited = self
            .free
            .wait_timeout_while(self.is_taken(), longest, |taken| *taken);
        let (mut is_taken, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if *is_taken {
            return None;
        }
        *is_taken = true;
        drop(is_taken);
        Some(Taken(self))
    }

    fn is_taken(&self) -> MutexGuard<'_, bool> {
        self.is_taken.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        *self.0.is_taken() = false;
        self.0.free.notify_one();
    }
}

impl Hub {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            bell: Bell::new(Arc::clone(&parts.clock)),
            parts,
            keep: Keep::default(),
            state: Mutex::default(),
            told: Condvar::new(),
            snapshot: Mutex::new(None),
            on_disk: OnceLock::new(),
            tokens: OnceLock::new(),
            reports: OnceLock::new(),
            asking: Turn::default(),
            looks: OnceLock::new(),
            lobby: Lobby::default(),
            #[cfg(unix)]
            commands: OnceLock::new(),
            #[cfg(unix)]
            running: Running::default(),
            me: Weak::clone(me),
        })
    }

    pub fn clock(&self) -> &dyn Clock {
        self.parts.clock.as_ref()
    }

    /// The zone this computer is in.
    pub fn zone(&self) -> Zone {
        (self.parts.zone)(self.clock().now())
    }

    /// Writes a sentence to the log.
    pub fn say(&self, sentence: &str) {
        (self.parts.say)(sentence);
    }

    /// Facts for [`crate::follow`] to store, as only it writes. What cannot be stored by
    /// its nature is left out, or it would be in the way of everything else for ever.
    /// Given back when too many wait already.
    pub fn push(&self, mut facts: Vec<Fact>) -> Result<(), Vec<Fact>> {
        facts.retain(|fact| fact.check().is_ok());
        match facts.is_empty() || self.bell.push(facts.clone()) {
            true => Ok(()),
            false => Err(facts),
        }
    }

    /// Makes [`crate::follow`] look at everything now.
    pub fn look_again(&self) {
        self.bell.look_again();
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whoever writes holds this until it told what it wrote: see [`Keep::writes`].
    pub(crate) fn writes(&self) -> Writing<'_> {
        self.keep.writes()
    }

    /// Something was taken in, or looked for. `up_to_date` is [`About::up_to_date`].
    pub(crate) fn hear(&self, fresh: &Freshness, up_to_date: Vec<String>, folders_left: usize) {
        self.note(&fresh.news, |state| {
            state.up_to_date = up_to_date;
            state.folders_left = folders_left;
            // Together: whoever waits for the one asks for the other next.
            if fresh.state == engine::State::CaughtUp {
                self.bell.done();
            }
        });
    }

    /// Something else is in the store now.
    pub(crate) fn announce(&self, news: &News) {
        self.note(news, |_| {});
    }

    fn note(&self, news: &News, also: impl FnOnce(&mut State)) {
        let now = self.clock().now();
        let zone = (self.parts.zone)(now);
        let by_others = self.keep.hear(news, Midnights::of(&zone, now));
        let programs = self.programs_if_due(news, now);
        let mut state = self.state();
        also(&mut state);
        let have_moved = programs.is_some_and(|programs| {
            let before = state.programs.replace(programs.clone());
            // Of none, the app learnt at its first question as well as from this.
            let before = before.map_or_else(BTreeMap::new, |(before, _)| before);
            before != programs.0
        });
        if have_moved {
            state.times.programs += 1;
        }
        if state.revision != news.from {
            state.known_from = news.from;
        }
        state.revision = news.to;
        let changed = changed_by(news).map(|topic| (topic, news.to));
        state.changed.extend(changed);
        if by_others || !news.topics.is_empty() || news.looked > 0 {
            state.times.news += 1;
            self.told.notify_all();
        } else if have_moved {
            self.told.notify_all();
        }
    }

    /// Which programs use each account, when that may have changed: a session was used or
    /// learnt whose it is, or the clock went past the last use of one. That is looked at
    /// whenever something was looked at, which is often.
    fn programs_if_due(&self, news: &News, now: UtcMs) -> Option<Programs> {
        let lapse = self.state().programs.as_ref().and_then(|(_, lapse)| *lapse);
        let is_used = |topic: &Topic| matches!(topic, Topic::Sessions | Topic::Accounts);
        if !news.topics.iter().any(is_used) && lapse.is_none_or(|lapse| lapse > now) {
            return None;
        }
        // What cannot be read now is read with the next news.
        self.with(now, |answers| answers.programs()).ok()
    }

    /// Everything was looked at once, so that what comes from now on is news.
    pub(crate) fn has_read_all(&self) {
        let mut state = self.state();
        if !state.read_all {
            state.read_all = true;
            state.reading = None;
            state.times.news += 1;
            self.told.notify_all();
        }
    }

    pub(crate) fn read_all(&self) -> bool {
        self.state().read_all
    }

    /// How far the first look is, which is no news to anybody but who asks.
    pub(crate) fn is_reading(&self, reading: Reading) {
        let mut state = self.state();
        if !state.read_all {
            state.reading = Some(reading);
        }
    }

    /// Who knows what the store takes on the disk. Said once, before anybody asks.
    pub fn on_disk(&self, look: LookOnDisk) {
        let _ = self.on_disk.set(look);
    }

    /// Who answers `/v1/look`, said once before anybody asks. Without it there is no such
    /// route, and a command reads the store itself.
    pub fn look_with(&self, looks: Box<dyn Looks>) {
        let _ = self.looks.set(looks);
    }

    pub(crate) fn looks(&self) -> Option<&dyn Looks> {
        self.looks.get().map(Box::as_ref)
    }

    pub(crate) fn lobby(&self) -> &Lobby {
        &self.lobby
    }

    /// Who runs the commands that are handed on at `/v1/run`, said once before anybody asks.
    /// Without it there is no such route, and the small program runs the whole one.
    #[cfg(unix)]
    pub fn run_with(&self, commands: Box<dyn Commands>) {
        let _ = self.commands.set(commands);
    }

    #[cfg(unix)]
    pub(crate) fn commands(&self) -> Option<&dyn Commands> {
        self.commands.get().map(Box::as_ref)
    }

    #[cfg(unix)]
    pub(crate) fn running(&self) -> &Running {
        &self.running
    }

    /// The daemon may have `open` files at once, as the system says (`None` where it says
    /// nothing): so many may wait at `/v1/look` as leave room for the rest.
    pub fn may_open(&self, open: Option<u64>) {
        self.lobby.hold_at_most(crate::looks::may_wait(open));
    }

    /// `None` when it is being dropped.
    pub(crate) fn shared(&self) -> Option<Arc<Self>> {
        self.me.upgrade()
    }

    /// Somebody else waits at `/v1/look` now, whose time may be the first that is up.
    pub(crate) fn wake_lobby(&self) {
        self.state().times.looks += 1;
        self.told.notify_all();
    }

    /// Who keeps the tokens that limits are asked for with, for `/v1/tokens`. Said once,
    /// before anybody asks.
    pub fn tokens_with(&self, desk: Box<dyn TokenDesk>) {
        let _ = self.tokens.set(desk);
    }

    pub(crate) fn desk(&self) -> Option<&dyn TokenDesk> {
        self.tokens.get().map(Box::as_ref)
    }

    /// What tells Pacer's makers, said once before anybody asks: without it, a switch that is
    /// changed is heard of at the next look of the settings file.
    pub fn reports_with(&self, reports: Box<dyn Reports>) {
        let _ = self.reports.set(reports);
    }

    /// A switch is to be turned off, before that is stored.
    pub(crate) fn reports_turning_off(&self, name: &SettingName) {
        if let Some(reports) = self.reports.get() {
            reports.turning_off(name);
        }
    }

    /// A switch was changed in the store.
    pub(crate) fn reports_changed(&self, name: &SettingName) {
        if let Some(reports) = self.reports.get() {
            reports.changed(name);
        }
    }

    /// Whether the switches hold yet. Without code that sends nothing waits for them.
    pub(crate) fn reports_carried(&self) -> bool {
        self.reports
            .get()
            .is_none_or(|reports| reports.is_carried())
    }

    pub(crate) fn reports_carry(&self) -> std::io::Result<()> {
        self.reports.get().map_or(Ok(()), |reports| reports.carry())
    }

    /// Who says where limits will stand at their resets, made with what it calls once it has
    /// worked out something that it had to say was being worked out. Said once, before anybody
    /// asks: without it, `/v1/limits/forecast` says nothing of where they end.
    pub fn forecast_with(
        self: &Arc<Self>,
        make: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> Box<dyn Forecasts>,
    ) {
        let hub = Arc::downgrade(self);
        let told = move || {
            if let Some(hub) = hub.upgrade() {
                hub.forecasts_changed();
            }
        };
        self.keep.forecast_with(make(Box::new(told)));
    }

    /// The forecasts can be others now. No other answer is.
    pub(crate) fn forecasts_changed(&self) {
        self.state().times.forecasts += 1;
        self.told.notify_all();
    }

    /// Who says where today's spend will stand at midnight, made with what it calls once it has
    /// worked out something that it had to say was being worked out. Said once, before anybody
    /// asks: without it, `/v1/usage/forecast` says nothing of where today ends.
    pub fn forecast_spend_with(
        self: &Arc<Self>,
        make: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> Box<dyn SpendForecasts>,
    ) {
        let hub = Arc::downgrade(self);
        let told = move || {
            if let Some(hub) = hub.upgrade() {
                hub.spend_forecasts_changed();
            }
        };
        self.keep.forecast_spend_with(make(Box::new(told)));
    }

    /// The forecast of today's spend can be another now. No other answer is.
    pub(crate) fn spend_forecasts_changed(&self) {
        self.state().times.spend += 1;
        self.told.notify_all();
    }

    pub(crate) fn store_now(&self) -> StoreNow {
        let is_read = self.state().read_all;
        let on_disk = self.on_disk.get().map(|look| look(is_read));
        let on_disk = on_disk.unwrap_or_default();
        let state = self.state();
        StoreNow {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.clock().now()),
            folder: on_disk.folder,
            bytes: on_disk.bytes,
            transcripts: on_disk.transcripts,
            is_read: state.read_all,
            reading: state.reading,
            import: on_disk.import,
        }
    }

    /// What answers of revision `since` can be wrong about by now: everything, when that is
    /// not known.
    pub(crate) fn changes_since(&self, since: Option<Revision>) -> Changes {
        let state = self.state();
        let known = state.known_from..=state.revision;
        let topics = match since.filter(|since| known.contains(since)) {
            Some(since) => {
                let newer = state.changed.iter().filter(|(_, at)| **at > since);
                newer.map(|(topic, _)| *topic).collect()
            }
            None => Changed::ALL.into(),
        };
        Changes {
            revision: state.revision.0,
            topics,
        }
    }

    /// Writes down how it stands with telemetry, which is no news to anybody.
    pub(crate) fn telemetry(&self, change: impl FnOnce(&mut Option<Telemetry>)) {
        change(&mut self.state().telemetry);
    }

    /// Writes down whether notices are shown here, as [`About::notices`] has it.
    pub(crate) fn notices(&self, word: Option<&'static str>) {
        self.state().notices = word.map(Into::into);
    }

    /// The file that paused sessions wait on, while it is kept as it should be.
    pub(crate) fn room_file(&self) -> Option<String> {
        self.state().room_file.clone()
    }

    /// Writes down whether the file that paused sessions wait on is kept as it should be, as
    /// [`About::room_file`] has it.
    pub(crate) fn keeps_room(&self, file: Option<&str>) {
        let mut state = self.state();
        if state.room_file.as_deref() != file {
            state.room_file = file.map(str::to_owned);
        }
    }

    /// So many messages are lost, as more came than could be stored.
    pub(crate) fn dropped(&self, messages: u64) {
        self.telemetry(|telemetry| {
            if let Some(telemetry) = telemetry {
                telemetry.dropped += messages;
            }
        });
    }

    pub(crate) fn times(&self) -> Times {
        self.state().times
    }

    /// How often there was news.
    pub(crate) fn news(&self) -> u64 {
        self.times().news
    }

    /// The widgets' file was written again. No answer is different for that.
    pub(crate) fn widgets_changed(&self) {
        self.state().times.widgets += 1;
        self.told.notify_all();
    }

    /// Something changed where the settings file is: there may be something to take in.
    pub fn settings_file_touched(&self) {
        self.state().times.touched += 1;
        self.told.notify_all();
    }

    /// How it stands with the settings file now. Whoever listens at `/v1/changes` hears
    /// `settings` when something is wrong with it, or no more: that it was read at the start
    /// and is fine is not news, or everybody who comes would hear of it.
    pub(crate) fn settings_file_is(&self, file: Option<SettingsFile>) {
        let wrong = |file: &Option<SettingsFile>| {
            let file = file.as_ref();
            file.map(|it| (it.problems.clone(), it.trouble.clone()))
                .unwrap_or_default()
        };
        let mut state = self.state();
        if state.settings_file != file {
            let is_news = wrong(&state.settings_file) != wrong(&file);
            state.settings_file = file;
            if is_news {
                state.times.file += 1;
                self.told.notify_all();
            }
        }
    }

    pub(crate) fn settings_file(&self) -> Option<SettingsFile> {
        self.state().settings_file.clone()
    }

    /// Sets these together, or takes back what was said of each that comes with `None`. All of
    /// it is in the store and in every answer when this returns, or none of it.
    pub fn change_settings(&self, changes: Vec<(SettingName, Option<Value>)>) -> StoreResult<()> {
        let done = self.want(move |engine, hub| {
            let stopping = hub.bell.stopping();
            let news = engine.change_all(&changes, WriterRole::Daemon, TO_SET, stopping)?;
            hub.announce(&news);
            Ok(())
        });
        done.recv()
            .unwrap_or(Err(StoreError::Busy(WriterRole::Daemon)))
    }

    /// How it stands with asking for limits, from whoever does.
    pub fn limits_online(&self, online: LimitsOnline) {
        let mut state = self.state();
        if *state.online == online {
            return;
        }
        state.online = Arc::new(online);
        state.times.online += 1;
        state.times.news += 1;
        drop(state);
        // The store is the same, and this is in the snapshot. Whoever makes one now holds it
        // until it is done, and has read what was there before.
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.told.notify_all();
    }

    /// When each account's login ends and whether it is signed out, from whoever asks for
    /// limits: `None` while nothing is said of them, as with limits off.
    pub fn logins_now(&self, logins: Option<Vec<LoginEnd>>) {
        let mut state = self.state();
        if state.logins.as_deref() == logins.as_ref() {
            return;
        }
        // Nothing said and no login known show the same: no field of an account changes, and
        // nobody has to ask again, as somebody who comes back would on every new start.
        let none: &[LoginEnd] = &[];
        let was = state.logins.as_deref().map_or(none, Vec::as_slice);
        let is_news = was != logins.as_deref().unwrap_or(none);
        state.logins = logins.map(Arc::new);
        if is_news {
            state.times.logins += 1;
        }
        drop(state);
        self.told.notify_all();
    }

    /// What was heard last of limits that did not move since they were stored. Every answer says
    /// from now on when that was. It is no news: nobody who shows them has to ask again.
    pub fn limits_said_again(&self, last: Vec<LimitReading>) {
        let mut state = self.state();
        if *state.said_again != last {
            if let Some(forecasts) = self.keep.forecasts() {
                forecasts.said_again(&last);
            }
            state.said_again = Arc::new(last);
        }
    }

    pub(crate) fn token(&self) -> &TokenFile {
        &self.parts.token
    }

    /// The API's port is open `at`, or not, and why. As the store has it at `of`, or on its
    /// way there.
    pub(crate) fn port_is(
        &self,
        at: Option<String>,
        trouble: Option<String>,
        of: Option<Revision>,
    ) {
        let mut state = self.state();
        let (was_at, was_trouble) = (&state.port.at, &state.port.trouble);
        if (was_at, was_trouble) != (&at, &trouble) {
            state.times.port += 1;
        }
        state.port = Port {
            at,
            trouble,
            ..Port::default()
        };
        state.port_of = of.unwrap_or(state.port_of);
        self.told.notify_all();
    }

    /// Somebody may come in there now who could not before, or the other way round.
    pub(crate) fn port_changed(&self) {
        self.state().times.port += 1;
        self.told.notify_all();
    }

    /// Waits until the port is as was said last, or until that takes too long.
    pub(crate) fn wait_for_port(&self) {
        let is_behind = |state: &mut State| {
            let said = state.changed.get(&Changed::Settings);
            said.is_some_and(|said| *said > state.port_of) && !self.bell.is_stopping()
        };
        let waited = self
            .told
            .wait_timeout_while(self.state(), FOLLOWING, is_behind);
        drop(waited);
    }

    pub(crate) fn port(&self) -> Port {
        let port = self.state().port.clone();
        let token = self.parts.token.read();
        Port {
            asks_for_token: !matches!(token, Ok(None)),
            trouble: port.trouble.or(token.err().filter(|_| port.at.is_some())),
            at: port.at,
        }
    }

    /// Waits for as long as `is_old` says so of what there was to tell, for at most `most`.
    pub(crate) fn wait_while(&self, most: Duration, is_old: impl Fn(Times) -> bool) {
        let waiting = |state: &mut State| is_old(state.times) && !self.bell.is_stopping();
        let _ = self.told.wait_timeout_while(self.state(), most, waiting);
    }

    /// Ends what waits here and in [`crate::follow`].
    pub fn stop(&self) {
        self.bell.stop();
        let state = self.state(); // or whoever is about to wait would miss it
        self.told.notify_all();
        drop(state);
    }

    pub(crate) fn about(&self) -> About {
        let port = Some(self.port());
        let state = self.state();
        About {
            up_to_date: state.up_to_date.clone(),
            folders_left: state.folders_left,
            telemetry: state.telemetry.clone(),
            notices: state.notices.clone(),
            room_file: state.room_file.clone(),
            port,
            ..self.parts.about.clone()
        }
    }

    /// The same once everything that was heard of is in the store, for a command that is
    /// about to answer from that. If it takes too long, nothing is up to date.
    pub(crate) fn about_now(&self) -> About {
        let is_stored = self.bell.hurry(HURRY);
        let mut about = self.about();
        about.up_to_date.retain(|_| is_stored);
        about
    }

    fn with<T>(&self, now: UtcMs, ask: impl FnOnce(&Answers) -> T) -> T {
        let (online, said_again, logins) = {
            let state = self.state();
            let logins = state.logins.clone();
            (
                Arc::clone(&state.online),
                Arc::clone(&state.said_again),
                logins,
            )
        };
        ask(&Answers {
            store: self.parts.store.as_ref(),
            names: &self.parts.names,
            keep: &self.keep,
            zone: &(self.parts.zone)(now),
            now,
            lag: self.lag(now),
            online: &online,
            said_again: &said_again,
            version: &self.parts.about.version,
            switcher: &self.parts.switcher,
            logins: logins.as_deref().map(Vec::as_slice),
        })
    }

    fn lag(&self, now: UtcMs) -> Option<i64> {
        let since = self.bell.waiting_since();
        Some(since.map_or(0, |since| seconds_between(since, now)))
    }

    /// The answer to a question that takes the store.
    pub(crate) fn reply(&self, target: &str) -> Reply {
        let reply = match target {
            "/v1/snapshot" => self.now().map(|now| Reply::json(&now.snapshot)),
            "/v1/settings" => {
                let settings = self.in_turn(|answers| answers.settings());
                let (file, is_carried) = (self.settings_file(), self.reports_carried());
                settings.map(|all| {
                    let all = all.with_port(&self.port()).with_file(file);
                    Reply::json(&reports::switches_as_done(all, is_carried))
                })
            }
            _ => self.in_turn(|answers| routes::reply(answers, target)),
        };
        reply.unwrap_or_else(|error| self.unanswered(&error))
    }

    /// What `ask` finds out, or what to say to whoever asked instead.
    pub(crate) fn ask<T>(
        &self,
        ask: impl FnOnce(&Answers) -> Result<T, Refused>,
    ) -> Result<T, Reply> {
        self.in_turn(ask).map_err(|refused| match refused {
            Refused::Reply(reply) => reply,
            Refused::Store(error) => self.unanswered(&error),
        })
    }

    /// One answer after the other, about `now`: the moment that who asks means, which is the
    /// clock's but for a moment.
    pub(crate) fn in_turn_at<T>(&self, now: UtcMs, ask: impl FnOnce(&Answers) -> T) -> T {
        let _asking = self.asking.take();
        self.with(now, ask)
    }

    /// The same, for one that has something else to do than wait for longer than `longest`.
    #[cfg(unix)]
    pub(crate) fn in_turn_within<T>(
        &self,
        longest: Duration,
        now: UtcMs,
        ask: impl FnOnce(&Answers) -> T,
    ) -> Option<T> {
        let _asking = self.asking.take_within(longest)?;
        Some(self.with(now, ask))
    }

    /// What reads the store for no answer, in its turn all the same: every reader at once
    /// has megabytes of its own.
    pub(crate) fn in_its_turn<T>(&self, read: impl FnOnce() -> T) -> T {
        let _asking = self.asking.take();
        read()
    }

    pub(crate) fn not_answered(&self, error: &StoreError) -> Reply {
        self.unanswered(error)
    }

    /// One answer after the other. What went wrong is for the caller to say.
    pub(crate) fn in_turn<T>(&self, ask: impl FnOnce(&Answers) -> T) -> T {
        let _asking = self.asking.take();
        self.with(self.clock().now(), ask)
    }

    fn unanswered(&self, error: &StoreError) -> Reply {
        // For whoever runs it. Who asked can only try again.
        self.say(&format!("A question could not be answered: {error}."));
        Reply::not_yet()
    }

    /// Has the thread that writes do `what`. What became of it comes here, or nothing when
    /// all is over.
    pub(crate) fn want<T: Send + 'static>(
        &self,
        what: impl FnOnce(&Engine, &Hub) -> StoreResult<T> + Send + 'static,
    ) -> Receiver<StoreResult<T>> {
        let (answer, told) = sync_channel(1);
        self.bell.want(Box::new(move |engine, hub| {
            // Nobody may be waiting any more.
            let _ = answer.send(what(engine, hub));
        }));
        told
    }

    pub(crate) fn want_set(
        &self,
        name: SettingName,
        value: Option<Value>,
    ) -> Receiver<StoreResult<()>> {
        self.want(move |engine, hub| {
            let (value, stopping) = (value.as_ref(), hub.bell.stopping());
            let news = engine.change(&name, value, WriterRole::Daemon, TO_SET, stopping)?;
            // First, so that whoever asked finds it in every answer from now on.
            hub.announce(&news);
            Ok(())
        })
    }

    /// Sets `name`, or takes back with `None` what was said of it. It is in the store and in
    /// every answer when this returns, or nothing was changed and there is something to say.
    pub(crate) fn change(&self, name: SettingName, value: Option<Value>) -> Result<(), Reply> {
        match self.want_set(name, value).recv() {
            Ok(Ok(())) => Ok(()),
            Ok(Err(StoreError::Invalid(why))) => Err(Reply::text(400, format!("{why}\n"))),
            Ok(Err(error)) => {
                self.say(&format!("A setting was not changed: {error}."));
                Err(Reply::not_now())
            }
            Err(_) => Err(Reply::not_now()),
        }
    }

    /// How things are for everybody. One answer for all who ask.
    pub(crate) fn now(&self) -> StoreResult<Now> {
        let now = self.clock().now();
        // Held while one is made, so that of many who ask at once the first makes it.
        let mut kept = self.snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        let store = &*self.parts.store;
        let (revision, told) = (store.revision()?, self.keep.told(store)?);
        let (said_again, forecasts) = {
            let state = self.state();
            (Arc::clone(&state.said_again), state.times.forecasts)
        };
        if let Some(kept) = kept.as_ref()
            && (kept.of, kept.told) == (revision, told)
            && Arc::ptr_eq(&kept.said_again, &said_again)
            && kept.forecasts == forecasts
            && (kept.made..kept.until).contains(&now)
        {
            let mut told = kept.now.clone();
            told.snapshot = told.snapshot.at(now);
            told.snapshot.data_source.ingest_lag_seconds = self.lag(now);
            return Ok(told);
        }
        let (made, tomorrow) = self.with(now, |answers| -> StoreResult<_> {
            let tomorrow = answers.zone.slots_of(answers.zone.day_of(now)).to.start();
            let accounts = self.keep.accounts(answers.store, now)?;
            let made = Now {
                snapshot: answers.snapshot(None)?,
                account: accounts.current().cloned(),
            };
            Ok((made, tomorrow))
        })?;
        let soon = UtcMs(now.0 + FRESH_MS);
        let resets = made.snapshot.resets().filter(|at| *at > now);
        *kept = Some(Kept {
            of: revision,
            told,
            said_again,
            forecasts,
            made: now,
            until: resets.chain([tomorrow, soon]).min().unwrap_or(soon),
            now: made.clone(),
        });
        Ok(made)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
