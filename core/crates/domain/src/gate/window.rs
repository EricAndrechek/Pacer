//! One limit at one look, whom it binds and where it makes work stop.

use super::burn::SLOWEST_READ;

/// A limit of one login, with all that the rules ask about it. Which window of which
/// provider it is shows only in its names.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Whose it is, without the realm. Empty when nobody knows.
    pub account: String,
    /// Names the limit among those of the account, on file too.
    pub id: String,
    /// What people are told.
    pub label: String,
    pub counts: Counts,
    pub percent: f64,
    /// By how many points the truth may be higher.
    pub low_by: f64,
    /// The provider said that it refuses requests over this limit, and nothing newer
    /// says that it stopped.
    pub refusing: bool,
    /// Seconds until it resets. 0 or less when that is due, and the reading older.
    pub resets_in: Option<i64>,
    pub length_ms: i64,
    pub half_hour: Option<f64>,
    pub ten_minutes: Option<f64>,
    /// How old the reading is, in seconds.
    pub read_ago: Option<i64>,
    /// See [`super::Burn::read_every`].
    pub read_every: i64,
    /// See [`super::Burn::read_for`].
    pub read_for: Option<i64>,
    /// Pacer's live estimate, judged instead of the reading (L5): then `percent` is its whole
    /// points.
    pub live: Option<Live>,
}

/// What Pacer says of a limit between its readings (`core/docs/live-estimate.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// The reading it starts from.
    pub reading: f64,
    /// To a tenth, where it is an estimate rather than the reading.
    pub estimate: Option<f64>,
    /// What its rates rest on: `own`, or any other word, which is not the login's own. `None`
    /// from a Pacer that does not say, which is taken at its word.
    pub basis: Option<String>,
    /// How old it was when it was read, in seconds.
    pub age: i64,
}

/// The oldest reading that a live estimate is judged on (L5): past it, the reading and its
/// padding. The estimate's error was measured on readings up to 15 minutes apart.
pub const LIVE_MOST_READ_AGO: i64 = 900;
/// How old an estimate the padding already allows for: past it, the climb since.
const LIVE_AGE_COVERED: f64 = 60.0;
/// From this burn the padding grows with it, and an estimate on rates that are not the login's
/// own is held to the reading's rule too.
const UNPROVEN_BURN: f64 = 60.0;
const SURGE_MINUTES: f64 = 4.0;

/// What draws on a limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Counts {
    #[default]
    Everything,
    /// These models, by whatever names they go.
    Models(Vec<String>),
    /// One model or a few, and nobody has told yet which.
    SomeModel,
}

impl Counts {
    /// From a name that is empty when everything counts.
    pub fn of(model: &str) -> Self {
        match model {
            "" => Self::Everything,
            model => Self::Models(vec![model.to_owned()]),
        }
    }

    /// Nothing for one that counts everything, or of which nobody knows what it counts.
    pub fn names(&self) -> String {
        match self {
            Self::Models(names) => names.join(", "),
            Self::Everything | Self::SomeModel => String::new(),
        }
    }
}

/// How far a live estimate can be under the truth, in points, by the burn (L5): the
/// ninety-fifth of how far the next reading was over it in the replays, 3 from 20%/h (2 before
/// the replays of `core/docs/live-estimate.md` found it a point short from 40%/h, and the
/// build's estimate a point short from 20%/h too), and from 60%/h four minutes of the burn.
fn live_padding(burn: f64) -> f64 {
    if burn >= UNPROVEN_BURN {
        (burn * SURGE_MINUTES / 60.0).ceil().max(3.0)
    } else if burn >= 20.0 {
        3.0
    } else {
        1.0
    }
}

/// With no burn to go by (L1).
const UNMEASURED_LIMIT: i64 = 98;
/// One jump between two readings makes a burn that would stop an empty window.
const LOWEST_LIMIT: i64 = 50;

impl Window {
    /// The faster of the two burns (L2).
    pub fn burn(&self) -> Option<f64> {
        match (self.half_hour, self.ten_minutes) {
            (Some(long), Some(short)) => Some(long.max(short)),
            (long, short) => long.or(short),
        }
    }

    /// 100 less what can be added before anyone looks again (L3). On a live estimate, less
    /// how far under the truth it can be (L5): that already counts the climb since the reading.
    pub fn safe_limit(&self) -> i64 {
        let Some(burn) = self.burn() else {
            return UNMEASURED_LIMIT.min(100 - self.low_by.ceil() as i64);
        };
        let reading = || {
            let unread = self.read_ago.unwrap_or(SLOWEST_READ) + self.read_every;
            burn.max(0.0) * unread as f64 / 3600.0
        };
        let climb = match &self.live {
            None => reading(),
            Some(live) => {
                let is_own = live.basis.as_deref().is_none_or(|basis| basis == "own");
                let older = (live.age as f64 - LIVE_AGE_COVERED).max(0.0);
                let padding = live_padding(burn) + f64::from(u8::from(!is_own));
                let climb = padding + burn.max(0.0) * older / 3600.0;
                // Never trusted further than the reading alone would be.
                match !is_own && burn >= UNPROVEN_BURN {
                    true => climb.max(reading()),
                    false => climb,
                }
            }
        };
        let climb = climb + self.low_by;
        LOWEST_LIMIT.max(100 - climb.max(1.0).ceil() as i64)
    }

    /// Judges `live` instead of the reading, where the reading is recent enough (L5). Its
    /// whole points are what is judged.
    pub fn judge_live(&mut self, live: Live, whole: f64) {
        if self.read_ago.is_some_and(|ago| ago <= LIVE_MOST_READ_AGO) {
            self.percent = whole;
            self.live = Some(live);
        }
    }

    /// The reading, live or not.
    pub fn reading(&self) -> f64 {
        self.live.as_ref().map_or(self.percent, |live| live.reading)
    }

    /// Where `bar` makes work stop (L4).
    pub fn limit(&self, bar: Bar) -> f64 {
        let safe = (self.safe_limit() - bar.margin) as f64;
        match bar.cap {
            None => safe,
            Some(cap) if bar.margin > 0 => cap.min(safe),
            Some(cap) => cap,
        }
    }

    /// The reading is of a window that has ended (W7).
    pub fn is_due(&self) -> bool {
        self.resets_in.is_some_and(|seconds| seconds <= 0)
    }

    pub fn is(&self, account: &str, id: &str) -> bool {
        self.account == account && self.id == id
    }
}

/// Where the caller wants to stop: `--cap` and `--margin`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bar {
    /// Instead of each window's safe limit.
    pub cap: Option<f64>,
    pub margin: i64,
}

/// Whose work is judged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Model {
    /// Any: every window binds.
    #[default]
    Any,
    Named(String),
    /// One of several that run at once, and nothing says which.
    Unclear,
}

impl Model {
    /// Whether a limit stops this work (W3, W4). One of which nobody knows what it counts
    /// stops no model that has a name: it would be the wrong one most times.
    pub fn is_bound_by(&self, limit: &Counts) -> bool {
        match (self, limit) {
            (_, Counts::Everything) | (Self::Any, _) => true,
            (Self::Unclear, _) | (Self::Named(_), Counts::SomeModel) => false,
            (Self::Named(model), Counts::Models(names)) => {
                let model = plain(model);
                names.iter().map(|of| plain(of)).any(|of| {
                    model.is_empty() || of.is_empty() || model.contains(&of) || of.contains(&model)
                })
            }
        }
    }
}

/// Whether two names are of one model: a provider says `Fable` where a caller says
/// `claude-fable-5-1`.
pub fn names_match(a: &str, b: &str) -> bool {
    let (a, b) = (plain(a), plain(b));
    if a.is_empty() || b.is_empty() {
        return a == b;
    }
    a.contains(&b) || b.contains(&a)
}

fn plain(name: &str) -> String {
    let kept = name.chars().filter(char::is_ascii_alphanumeric);
    kept.map(|c| c.to_ascii_lowercase()).collect()
}

/// `--window` (W5): a part of the label or of the id, in any case.
pub fn watches(wanted: &str, label: &str, id: &str) -> bool {
    let wanted = wanted.to_lowercase();
    let in_name = |name: &str| name.to_lowercase().contains(&wanted);
    wanted.is_empty() || wanted == "all" || in_name(label) || in_name(id)
}
