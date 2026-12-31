//! What a wait has to say, as data: whoever prints it knows the words.

use super::super::{Headroom, NextRoom, Outlook, Stop};
use crate::UtcMs;

/// What follows from one look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Step {
    /// In this order, each once.
    pub says: Vec<Say>,
    /// What to write down about the pause it holds to.
    pub record: Option<Paused>,
    /// `None` is to look again.
    pub end: Option<End>,
    /// Look again at once, not after an interval: the pause it holds to just changed.
    pub at_once: bool,
}

/// Why the limits could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// Nothing answered.
    Silent,
    /// There was an answer, and no limits in it.
    Empty,
    Refused,
    BadToken,
}

/// A pause as it is written down.
#[derive(Debug, Clone, PartialEq)]
pub struct Paused {
    pub stop: Stop,
    pub left: Option<i64>,
    pub outlook: Outlook,
    pub note: Note,
}

/// What the pause waits for.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    ForReset,
    /// For more room on a login it switched to.
    ForRoom,
    /// For a switch that is expected now.
    ForSwitch,
    /// For the switcher's next room.
    ForNextRoom(UtcMs),
    /// For the switcher to answer a limit that it has not seen yet.
    ForAnswer,
    /// Another full window resets first.
    ForSooner {
        stop: Stop,
        left: Option<i64>,
    },
    /// For nothing: it is too long to wait.
    TooFar,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Say {
    /// No answer, and it holds on.
    Unread(Unread),
    SilentUntilReset,
    /// The login moved and the limits are still those of `was`.
    LoginMoved {
        to: String,
        was: Vec<String>,
    },
    SwitchedFull {
        from: String,
        to: String,
        stop: Stop,
    },
    /// `stop` is of the new login.
    SwitchedShort {
        from: String,
        stop: Stop,
        needed: Headroom,
    },
    /// For the window to reset, or for room elsewhere before that.
    Waiting {
        stop: Stop,
        left: Option<i64>,
        room: Option<UtcMs>,
    },
    /// The window would pass by now, and is held to all the same (T2).
    LimitRose {
        label: String,
        percent: f64,
        limit: f64,
        held: f64,
    },
    WaitingForSwitch {
        stop: Stop,
        left: Option<i64>,
    },
    /// For at most `within` seconds.
    WaitingForRoom {
        stop: Stop,
        left: Option<i64>,
        at: UtcMs,
        within: i64,
    },
    /// For the switcher to answer, for at most `within` seconds.
    WaitingForAnswer {
        stop: Stop,
        left: Option<i64>,
        within: i64,
    },
    /// `stop` is too far off, and `sooner` is full as well.
    WaitingForSooner {
        stop: Stop,
        left: Option<i64>,
        sooner: Stop,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// There was nothing to wait for.
    Room,
    Resumed(Resumed),
    /// The reset of this window came while nobody answered.
    Unconfirmed(Stop),
    TooFar(Box<TooFar>),
    Unread(Unread),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Resumed {
    Reset {
        label: String,
    },
    Fell {
        label: String,
        percent: Option<f64>,
        limit: f64,
    },
    /// The provider takes requests again, before the window reset.
    Accepted {
        label: String,
        percent: Option<f64>,
    },
    Switched {
        from: String,
        to: String,
    },
    /// The work runs another model now, which that window does not stop.
    OtherModel {
        label: String,
    },
    /// After a switch, as much as was asked for.
    RoomOnNew {
        account: String,
        label: String,
        percent: Option<f64>,
        points: i64,
    },
}

/// A pause that is not slept through (T5), with what else its reader can use.
#[derive(Debug, Clone, PartialEq)]
pub struct TooFar {
    /// As it reads now.
    pub stop: Stop,
    pub paused: Paused,
    /// The switcher's next room, when it comes before the reset and is still further
    /// off than a wait holds for.
    pub room_too_far: Option<UtcMs>,
    /// The room it waited for did not come.
    pub room_ended: Option<RoomEnded>,
    /// A switcher had a login with room and did not move to it in time.
    pub no_switch: bool,
    pub next_room: Option<NextRoom>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomEnded {
    /// Another login resets sooner than this one: in so many seconds.
    pub other_free_in: Option<i64>,
    pub why: RoomGone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomGone {
    SwitcherStopped,
    /// See [`TooFar::no_switch`].
    NoSwitch,
    /// It was due then.
    NotUsed(UtcMs),
    NotHolding,
    NotExpected,
    /// It stayed on this login and did not answer its limit in time.
    NotAnswered,
}
