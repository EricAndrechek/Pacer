//! When work has to stop and when it can go on: the rules of `docs/gate.md`, whose
//! ids stand beside the code that follows them.
//!
//! Arithmetic only. Nothing here has a clock, reads a file, sleeps or makes a
//! sentence: the caller says what was read and what time it is, and gets back a
//! decision with its reasons as data. Amounts are in points, 100 to a limit, and a
//! rate is points per hour. Times between things are whole seconds, as people and
//! the verdict on file have them; moments are [`UtcMs`].
//!
//! [`UtcMs`]: crate::UtcMs

mod burn;
mod hold;
mod logins;
mod recorded;
mod switcher;
mod told;
mod verdict;
mod wait;
mod window;

pub use burn::{Burn, Reading, burn, reach_ms};
pub use hold::{Anchor, Release};
pub use logins::{Headroom, Level, Login, State, headroom, judge_logins};
pub use recorded::{CLOCK_SKEW, Cap, Mismatch, Recorded, Stale, Status, Wanted};
pub use switcher::{Heartbeat, NextRoom, Outlook, ROOM_GRACE_MS, ROOM_HOLD_DAYS, same_login};
pub use told::{
    Belief, Believed, FAR_UNDER, LONGEST_ANSWER_MS, PAST_ANSWERS_MS, Told, believe,
    is_from_before_fall,
};
pub use verdict::{GoEnd, Stop, Why, full, go_end, go_life, named, pause};
pub use wait::{
    End, Look, Note, Patience, Paused, Resumed, RoomEnded, RoomGone, Say, Step, TooFar, Unread,
    Wait, WaitRules, outlook,
};
pub use window::{Bar, Counts, LIVE_MOST_READ_AGO, Live, Model, Window, names_match, watches};

const SECOND_MS: i64 = 1_000;
const MINUTE_MS: i64 = 60 * SECOND_MS;
