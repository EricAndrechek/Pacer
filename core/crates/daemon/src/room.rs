//! The file that paused sessions wait on (`core/docs/gate.md`, "A wait with no process"): for
//! each login, which of its limits work waits for, how much of each is used and until when. The
//! plugin for agents reads it inside Claude Code every few seconds, and asks `pacer gate` only
//! where it says that there may be room. So a paused session waits with no process of its own:
//! thirty of them were thirty `pacer wait`s, 15 to 18 MB each, that looked at the store together
//! whenever a limit was read.
//!
//! A window is held from the first time the gate's rules find it full until it is used less than
//! the lowest limit it was full at since, it resets, or a reading of another cycle says it did:
//! as a wait holds a pause (T2, T3). A limit that rises because everyone stopped is not room.
//!
//! It is written whole, beside and renamed, only when a line changes, with a revision one
//! higher. With the time alone a line changes only at a held window's reset, or where a live
//! estimate holds one, as that estimate stops counting (L5): a daemon with nothing to do writes
//! nothing. While it holds a window it touches the file every five minutes, so that a session
//! can tell a file that is kept from one that nobody keeps any more.
//!
//! While it is kept as it should be, the daemon says where it is ([`About::room_file`]), and a
//! gate that pauses hands that on: only then does a session wait on it. What fails is tried
//! again, soon and then every minute, and said once; a fault in a look starts the keeping again
//! from what the file says.
//!
//! [`About::room_file`]: pacer_api::About::room_file

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use std::{io, mem};

use pacer_api::Changed;
use pacer_domain::UtcMs;
use pacer_domain::gate::{Anchor, Bar, Counts, LIVE_MOST_READ_AGO, Stop, Why, full};
use pacer_ports::{Revision, StoreResult};
use serde::{Deserialize, Serialize};

use crate::answers::Judged;
use crate::hub::{Hub, Times};
use crate::widgets::Put;

/// Its name in the data folder.
pub const ROOM_FILE: &str = "room.json";

/// What the file holds now, if there is one: from this daemon, or the one before it.
pub type Seen = Box<dyn Fn() -> Option<Vec<u8>> + Send>;

/// Gives the file the time of now, and changes nothing in it. One that is not there is an error.
pub type Touch = Box<dyn Fn() -> io::Result<()> + Send>;

/// The name of its thread.
pub const ROOM: &str = "room";

const VERSION: u32 = 1;

/// News comes in bursts, as thirty sessions answer at once: one look for all that came within
/// this, which is as long as the limits are kept as they were (`keep.rs`).
const GAP: Duration = Duration::from_secs(1);

/// While a window that is not held is this near its limit, a live estimate can make it full
/// without a reading (L5): it is looked at again for requests, at most every few seconds.
const NEAR_POINTS: f64 = 5.0;
const ESTIMATES_EVERY_MS: i64 = 5_000;

/// Looked at this often when nothing changes, and put back if somebody took it away.
const AT_LEAST_EVERY_MS: i64 = 60 * 60 * 1000;
const AT_LEAST_EVERY: Duration = Duration::from_millis(AT_LEAST_EVERY_MS.unsigned_abs());

/// While a window is held, looked at at least this often.
const AWAKE: Duration = Duration::from_secs(60);

/// While a window is held, the file is touched this often, though nothing in it changes: a
/// session that waits on it gives it up as kept by nobody once it was not touched for a quarter
/// of an hour, as when the daemon ended without a word, and its wait goes to `pacer wait`.
const TOUCH_EVERY_MS: i64 = 5 * 60 * 1000;

/// A reset is looked at this long after it: the clocks of the server and of this computer
/// differ by a little. So is the end of an estimate, whose reading's age is in whole seconds.
const PAST_RESET_MS: i64 = 500;

/// How soon what failed is tried again: a look, a write, or all of it after a fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Retry {
    /// The first time: a store that is busy, or a disk that was full, is not for long.
    pub soon: Duration,
    /// Every time after that, for as long as it fails.
    pub later: Duration,
}

const RETRY: Retry = Retry {
    soon: Duration::from_secs(5),
    later: Duration::from_secs(60),
};

/// The file, as the plugin reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomFile {
    pub version: u32,
    /// One higher each time a line changes.
    pub rev: u64,
    pub logins: Vec<Line>,
}

/// One login: `room` when work on it waits for none of its limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// As the gate names it in `tripAccount`: empty for the login that nobody named.
    pub account: String,
    /// The machine is signed in with it.
    pub active: bool,
    pub room: bool,
    pub full: Vec<Held>,
}

/// A window that work waits for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// As the gate names it in `tripIdentity`.
    pub window: String,
    pub label: String,
    /// Whose work it stops (W3): `all`, the models it counts, or `unknown` when nobody has
    /// told which model a limit of one model is of; that stops no model by name.
    pub models: Models,
    /// The lowest limit it was full at since: it is held until it is used less than that.
    pub limit: f64,
    /// How much of it is used, as the gate judges that: cut to a tenth. A pause that began at a
    /// higher limit has room under that (T2), and asks the gate when this is under it.
    pub percent: f64,
    /// The server refuses requests, whatever the level.
    pub refusing: bool,
    /// When it resets, in milliseconds since 1970. `None` when nobody said.
    pub until: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Models {
    These(Vec<String>),
    Word(String),
}

const ALL: &str = "all";
const UNKNOWN: &str = "unknown";

impl Models {
    fn of(counts: &Counts) -> Self {
        match counts {
            Counts::Everything => Self::Word(ALL.to_owned()),
            Counts::Models(models) => Self::These(models.clone()),
            Counts::SomeModel => Self::Word(UNKNOWN.to_owned()),
        }
    }

    fn counts(&self) -> Counts {
        match self {
            Self::These(models) => Counts::Models(models.clone()),
            Self::Word(word) if word == ALL => Counts::Everything,
            Self::Word(_) => Counts::SomeModel,
        }
    }
}

/// Which windows are held, and what the file says.
#[derive(Debug, Default)]
pub(crate) struct Rooms {
    held: BTreeMap<(String, String), Hold>,
    rev: u64,
    lines: Option<Vec<Line>>,
    /// Some window that is not held was near its limit at the last look.
    is_near: bool,
    /// When the first of what holds a window stops counting with the time alone, as of the last
    /// look: a live estimate (L5), as its reading is judged then, which can be under the limit, or
    /// a refusal that did not say how long it stands.
    counts_until: Option<UtcMs>,
}

#[derive(Debug, Clone)]
struct Hold {
    anchor: Anchor,
    counts: Counts,
    /// As it was judged last.
    percent: f64,
    refusing: bool,
}

impl Rooms {
    /// Goes on from what the file says, so that a daemon that starts again holds what the one
    /// before held: at the limit of then, as no limit is lower once everyone has stopped.
    pub(crate) fn from_file(text: Option<&[u8]>, now: UtcMs) -> Self {
        let Some(file) = text.and_then(|text| serde_json::from_slice::<RoomFile>(text).ok()) else {
            return Self::default();
        };
        let mut rooms = Self {
            rev: file.rev,
            ..Self::default()
        };
        if file.version != VERSION {
            return rooms;
        }
        for line in &file.logins {
            for held in &line.full {
                let resets = held.until.map(UtcMs);
                let stop = Stop {
                    account: line.account.clone(),
                    id: held.window.clone(),
                    label: held.label.clone(),
                    counts: held.models.counts(),
                    percent: held.limit,
                    resets_in: resets.map(|resets| (resets.0 - now.0).div_euclid(1000)),
                    why: Why::Limit,
                    limit: held.limit,
                    safe: held.limit as i64,
                    from_safe: true,
                    others_undated: false,
                };
                let hold = Hold {
                    anchor: Anchor { stop, resets },
                    counts: held.models.counts(),
                    percent: held.percent,
                    refusing: held.refusing,
                };
                rooms.held.insert(key(&hold.anchor.stop), hold);
            }
        }
        rooms.lines = Some(file.logins);
        rooms
    }

    /// Judges `judged` as the gate would, and says whether a line is different now.
    pub(crate) fn judge(&mut self, judged: &Judged, now: UtcMs) -> bool {
        let windows = &judged.windows;
        // What lets a held window go (T3). One that nobody tells of any more holds until its
        // reset, and without one it says nothing.
        self.held.retain(|(account, id), hold| {
            let is_there = windows.iter().any(|window| window.is(account, id));
            let goes = hold.anchor.release(windows, now).is_some();
            !goes && (is_there || hold.anchor.resets.is_some())
        });
        // What is full now is held from now on, at the lowest limit it was full at.
        let bar = Bar::default();
        for stop in full(windows, bar) {
            match self.held.get_mut(&key(&stop)) {
                Some(hold) if stop.limit < hold.anchor.stop.limit => {
                    hold.anchor.stop.limit = stop.limit;
                    hold.anchor.stop.safe = stop.safe;
                }
                Some(_) => {}
                None => {
                    let hold = Hold {
                        counts: Counts::default(),
                        percent: stop.percent,
                        refusing: false,
                        anchor: Anchor::new(stop, now),
                    };
                    self.held.insert(key(&hold.anchor.stop), hold);
                }
            }
        }
        for ((account, id), hold) in &mut self.held {
            if let Some(window) = windows.iter().find(|window| window.is(account, id)) {
                hold.counts = window.counts.clone();
                hold.percent = window.percent;
                hold.refusing = window.refusing;
            }
        }
        self.is_near = windows.iter().any(|window| {
            let is_held = self
                .held
                .contains_key(&(window.account.clone(), window.id.clone()));
            !is_held && !window.is_due() && window.percent + NEAR_POINTS >= window.limit(bar)
        });
        // A window is judged on its estimate only while the reading is recent enough. Each
        // reading after this one is news, and moves this with it.
        let ends = windows.iter().filter_map(|window| {
            let is_held = self
                .held
                .contains_key(&(window.account.clone(), window.id.clone()));
            let ago = window
                .read_ago
                .filter(|_| is_held && window.live.is_some())?;
            let left = (LIVE_MOST_READ_AGO + 1 - ago).max(0);
            Some(UtcMs(now.0 + left * 1000 + PAST_RESET_MS))
        });
        let refusal_ends = judged.refusal_ends;
        let refusal_ends = refusal_ends.map(|ends| UtcMs(ends.0 + PAST_RESET_MS));
        self.counts_until = ends.chain(refusal_ends).min();
        let lines = self.lines_now(judged);
        if self.lines.as_ref() == Some(&lines) {
            return false;
        }
        self.lines = Some(lines);
        self.rev += 1;
        true
    }

    fn lines_now(&self, judged: &Judged) -> Vec<Line> {
        let mut accounts: BTreeSet<&str> = judged.windows.iter().map(|w| &*w.account).collect();
        accounts.extend(judged.active.as_deref());
        accounts.extend(self.held.keys().map(|(account, _)| account.as_str()));
        let lines = accounts.into_iter().map(|account| {
            let held = self
                .held
                .values()
                .filter(|hold| hold.anchor.stop.account == account);
            let full: Vec<Held> = held
                .map(|hold| Held {
                    window: hold.anchor.stop.id.clone(),
                    label: hold.anchor.stop.label.clone(),
                    models: Models::of(&hold.counts),
                    limit: hold.anchor.stop.limit,
                    percent: (hold.percent * 10.0).floor() / 10.0,
                    refusing: hold.refusing,
                    until: hold.anchor.resets.map(|resets| resets.0),
                })
                .collect();
            Line {
                account: account.to_owned(),
                active: judged.active.as_deref() == Some(account),
                room: full.is_empty(),
                full,
            }
        });
        lines.collect()
    }

    /// The file as it is to be written.
    pub(crate) fn text(&self) -> Vec<u8> {
        let file = RoomFile {
            version: VERSION,
            rev: self.rev,
            logins: self.lines.clone().unwrap_or_default(),
        };
        let mut text = serde_json::to_vec_pretty(&file).unwrap_or_default();
        text.push(b'\n');
        text
    }

    fn is_holding(&self) -> bool {
        !self.held.is_empty()
    }

    /// The first of the held windows to reset, which lets it go without anything stored.
    fn next_reset(&self) -> Option<UtcMs> {
        let resets = self.held.values().filter_map(|hold| hold.anchor.resets);
        resets.min()
    }
}

fn key(stop: &Stop) -> (String, String) {
    (stop.account.clone(), stop.id.clone())
}

/// Where the file is, and how it is written and read.
pub struct Room {
    /// Its path, as a gate hands it on.
    pub at: String,
    /// Writes it where it belongs when it is not the same already.
    pub put: Put,
    /// What is there now.
    pub seen: Seen,
    pub touch: Touch,
}

/// What the gate would judge now, and when that is.
type Look = Box<dyn Fn(&Hub) -> StoreResult<(Judged, UtcMs)> + Send>;

/// Keeps the file on a thread of its own for as long as the process runs.
pub fn keep_room(room: Room, hub: &Arc<Hub>) -> io::Result<()> {
    let look: Look = Box::new(|hub| hub.in_turn(|answers| Ok((answers.judged()?, answers.now))));
    keep_room_with(room, hub, RETRY, look)
}

pub(crate) fn keep_room_with(
    room: Room,
    hub: &Arc<Hub>,
    retry: Retry,
    look: Look,
) -> io::Result<()> {
    let hub = Arc::clone(hub);
    let thread = thread::Builder::new().name(ROOM.to_owned());
    thread.spawn(move || {
        let mut faults = Streak::default();
        while !hub.bell.is_stopping() {
            // A fault would leave the file as it was for good, while the socket stays and says
            // that a daemon runs: it is kept again, from what the file says.
            let keeping = || keep(&room, &hub, retry, &look, &mut faults);
            if panic::catch_unwind(AssertUnwindSafe(keeping)).is_ok() {
                break;
            }
            hub.keeps_room(None);
            let wait = faults.failed(&hub, retry, || {
                "The file of paused sessions was left after a fault, and is kept again in a moment."
                    .to_owned()
            });
            hub.bell.pause(wait);
        }
        hub.keeps_room(None);
    })?;
    Ok(())
}

/// Until the process stops, or a fault.
fn keep(room: &Room, hub: &Hub, retry: Retry, look: &Look, faults: &mut Streak) {
    let mut rooms = Rooms::from_file((room.seen)().as_deref(), hub.clock().now());
    let (mut looking, mut writing) = (Streak::default(), Streak::default());
    let mut is_put = false;
    // When the file was written or touched last, by this daemon.
    let mut kept: Option<UtcMs> = None;
    let mut last: Option<Judging> = None;
    let mut has_looked = false;
    while !hub.bell.is_stopping() {
        // Before looking: what comes while it looks is for the next time.
        let times = hub.times();
        let changes = hub.changes_since(last.map(|last| last.revision));
        let now = hub.clock().now();
        let due = match last {
            // Once after the start, and again after a write that failed.
            Some(last) if is_put => due(&rooms, last, times, now, &changes.topics),
            _ => Due::Now,
        };
        if due == Due::Now {
            let is_hourly = last.is_some_and(|last| !is_within_the_hour(last, now));
            let (judged, at) = match look(hub) {
                Ok(judged) => judged,
                Err(error) => {
                    // What it was to look at is still to be looked at: nothing is put down as
                    // seen.
                    hub.keeps_room(None);
                    let wait = looking.failed(hub, retry, || {
                        format!(
                            "The file of paused sessions waits, as the limits cannot be read: \
                             {error}."
                        )
                    });
                    hub.bell.pause(wait);
                    continue;
                }
            };
            looking.over();
            // Faults end only with a pass from one look to the next: one that comes after every
            // look is said once, not again at each start, every few seconds.
            if mem::replace(&mut has_looked, true) {
                faults.over();
            }
            // Only when a line changed, once after the start, where it may be missing or of
            // another version, and every hour, where somebody may have taken it away: a look
            // that changes nothing opens no file.
            let mut wait = GAP;
            if rooms.judge(&judged, at) || !is_put || is_hourly {
                match (room.put)(&rooms.text()) {
                    Ok(is_new) => {
                        is_put = true;
                        writing.over();
                        if is_new {
                            kept = Some(at);
                        }
                    }
                    Err(error) => {
                        is_put = false;
                        wait = writing.failed(hub, retry, || {
                            format!("The file of paused sessions cannot be written: {error}.")
                        });
                    }
                }
            }
            hub.keeps_room(is_put.then_some(room.at.as_str()));
            last = Some(Judging {
                revision: Revision(changes.revision),
                forecasts: times.forecasts,
                at: now,
            });
            hub.bell.pause(wait);
            continue;
        }
        let touch = rooms.is_holding().then(|| match kept {
            Some(kept) => UtcMs(kept.0 + TOUCH_EVERY_MS),
            None => now,
        });
        if touch.is_some_and(|touch| now >= touch) {
            // A file that is not there any more, or cannot be touched, is put back at once.
            match (room.touch)() {
                Ok(()) => kept = Some(now),
                Err(_) => is_put = false,
            }
            continue;
        }
        let reset = rooms
            .next_reset()
            .map(|resets| UtcMs(resets.0 + PAST_RESET_MS));
        let next = [reset, rooms.counts_until, touch].into_iter().flatten();
        let next = next.min().map(|at| millis((at.0 - now.0).max(0)));
        // A wait of the system does not count while the computer sleeps: a reset is looked
        // at within a minute of waking.
        let mut most = next.map_or(AT_LEAST_EVERY, |left| left.min(AWAKE));
        if let Due::In(left) = due {
            most = most.min(left);
        }
        let is_near = rooms.is_near;
        hub.wait_while(most, |later| {
            later.news == times.news && (!is_near || later.forecasts == times.forecasts)
        });
    }
}

/// Something that fails again and again: said the first time, and tried again soon, then later.
#[derive(Debug, Default)]
struct Streak(u32);

impl Streak {
    fn failed(&mut self, hub: &Hub, retry: Retry, said: impl FnOnce() -> String) -> Duration {
        if self.0 == 0 {
            hub.say(&said());
        }
        self.0 = self.0.saturating_add(1);
        if self.0 == 1 { retry.soon } else { retry.later }
    }

    fn over(&mut self) {
        self.0 = 0;
    }
}

fn millis(ms: i64) -> Duration {
    Duration::from_millis(ms.unsigned_abs())
}

fn is_within_the_hour(last: Judging, now: UtcMs) -> bool {
    (0..AT_LEAST_EVERY_MS).contains(&(now.0 - last.at.0))
}

/// What was looked at last, and when.
#[derive(Debug, Clone, Copy)]
struct Judging {
    revision: Revision,
    forecasts: u64,
    at: UtcMs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Now,
    /// An estimate may have moved, and it is looked at no more often than every few seconds.
    In(Duration),
    /// Until there is news.
    Later,
}

/// Whether to look again: what came since the last look is of the limits or of who is signed
/// in, a held window is due to reset, the estimate or the refusal that holds one stops counting,
/// or it was not looked at for an hour. Requests, nearly all that is ever stored, change nothing here, but
/// where a window is near its limit and not held: an estimate of it moves with them, and with
/// what forecasts go by.
fn due(rooms: &Rooms, last: Judging, times: Times, now: UtcMs, topics: &[Changed]) -> Due {
    let is_told = topics
        .iter()
        .any(|topic| matches!(topic, Changed::Limits | Changed::Accounts));
    let is_reset = rooms
        .next_reset()
        .is_some_and(|resets| now.0 >= resets.0 + PAST_RESET_MS);
    let has_ended = rooms.counts_until.is_some_and(|ends| now >= ends);
    let since = now.0 - last.at.0;
    if is_told || is_reset || has_ended || !is_within_the_hour(last, now) {
        return Due::Now;
    }
    let has_moved = topics.contains(&Changed::Usage) || times.forecasts != last.forecasts;
    if !(rooms.is_near && has_moved) {
        return Due::Later;
    }
    match ESTIMATES_EVERY_MS - since {
        ..=0 => Due::Now,
        left => Due::In(millis(left)),
    }
}

#[cfg(test)]
mod tests;
