//! A wait that goes on as another build of Pacer: after an update, in the same process, from the
//! very look at which it was (`core/docs/gate.md`, "A wait and an update").
//!
//! What it knows and its words do not say goes along in one variable. Whatever is in it is read
//! by every later version. So a field keeps its name and what it means, one that is added has a
//! `#[serde(default)]`, and one that is not known is passed over. The text of `tests/goes_on.rs`
//! beside this is what the first version wrote, and is to be read for good.

use pacer_domain::UtcMs;
use pacer_domain::gate::{Patience, Wait};
use serde::{Deserialize, Serialize};

use crate::gate::pacing::Pacing;
use crate::gate::settings::Settings;
use crate::gate::{Env, Exit, Gate, process_id};

/// Where the state is, for the program that goes on.
pub const VARIABLE: &str = "PACE_WAIT_GOES_ON";

/// Of a text that an older version must not read. Not of one with more in it.
const VERSION: u32 = 1;

/// All that a wait knows at the top of its loop, with what it was asked. No path and no secret
/// is in it: whoever may look at this user's processes can read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Along {
    v: u32,
    /// The process that wrote it, which is the one that goes on. A process that one of them
    /// starts is given the variable too, and is no such wait.
    pid: u32,
    /// Who started the wait, where it ends with them.
    parent: Option<u32>,
    /// `gate` or `informed`: `pacer mode` can have said otherwise since it began.
    pacing: String,
    /// What it was asked and what it took over from the gate before it, the model among it.
    settings: Settings,
    /// [`Gate::listed`]
    listed: Option<bool>,
    at: At,
}

/// Which loop it is in, and all that this one keeps from look to look.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum At {
    /// Out of a pause, or through the next one.
    Pause(Box<InPause>),
    /// Up to a pause.
    Room(InRoom),
}

/// [`Gate::until_over`]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InPause {
    pub wait: Wait,
    /// For spare capacity (H4): at the last look, and at any.
    pub is_held: bool,
    pub was_held: bool,
    /// The window that somebody named was found (W5).
    pub is_checked: bool,
    /// It has not looked yet.
    pub is_first: bool,
}

/// [`Gate::until_pause`]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InRoom {
    /// `--max-wait` counts from here.
    pub started: UtcMs,
    pub patience: Patience,
    pub is_checked: bool,
}

impl Along {
    /// What the program before left for this one. Nothing where there is no such text, or none
    /// that can be read: then this is a wait that begins, by the verdict on file.
    pub fn left_in(env: &Env) -> Option<Self> {
        let left: Self = serde_json::from_str(env.get(VARIABLE)?).ok()?;
        (left.v == VERSION && left.pid == process_id()).then_some(left)
    }
}

impl Gate<'_> {
    /// Where another build runs by now, this wait goes on as that, and does not come back. So
    /// nothing comes of it where there is none, or where that cannot be done: then it goes on as
    /// it is. (Only what stands in for the system in a test comes back with an end.)
    pub(super) fn goes_on_as_newer(&mut self, at: impl FnOnce() -> At) -> Option<Exit> {
        let program = self.known.newer()?;
        let along = Along {
            v: VERSION,
            pid: process_id(),
            parent: self.parent,
            pacing: self.pacing.word().to_owned(),
            settings: self.settings.clone(),
            listed: self.listed,
            at: at(),
        };
        let along = serde_json::to_string(&along).ok()?;
        self.io.go_on_as(&program, (VARIABLE, &along))
    }

    /// The wait of the program before, from where that one was. It says nothing of the change:
    /// whoever reads this hears one wait.
    pub fn goes_on(&mut self, along: Along) -> Result<Exit, Exit> {
        self.pacing = Pacing::named(&along.pacing).unwrap_or(self.pacing);
        self.parent = along.parent;
        self.settings = along.settings;
        self.listed = along.listed;
        self.by_own_model = self.goes_by_own_model();
        let rules = self.wait_rules();
        match along.at {
            At::Pause(at) => {
                let wait = at.wait.going_by(rules);
                self.until_over(InPause { wait, ..*at }, rules.interval)
            }
            At::Room(at) => self.until_pause(at, &rules),
        }
    }
}
