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
}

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

    /// 100 less what can be added before anyone looks again (L3).
    pub fn safe_limit(&self) -> i64 {
        let Some(burn) = self.burn() else {
            return UNMEASURED_LIMIT.min(100 - self.low_by.ceil() as i64);
        };
        let unread = self.read_ago.unwrap_or(SLOWEST_READ) + self.read_every;
        let climb = burn.max(0.0) * unread as f64 / 3600.0 + self.low_by;
        LOWEST_LIMIT.max(100 - climb.max(1.0).ceil() as i64)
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
