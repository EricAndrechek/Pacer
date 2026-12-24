//! `/v1/snapshot`: how things are now.

use std::collections::BTreeMap;

use pacer_domain::UtcMs;
use serde::Serialize;

use crate::{Moment, SCHEMA_VERSION, Trouble, Understood, seconds_between};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub schema_version: u32,
    pub generated_at: Moment,
    /// The account that was asked for. Without one, cost and tokens are of all of
    /// them, and limits of the one that is logged in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub limits: Limits,
    pub cost: Cost,
    pub tokens: TodayTokens,
    pub pace: Pace,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Running>,
    /// What was used beyond the plan. Nothing reports it yet.
    #[serde(rename = "overageUSD")]
    pub overage_usd: f64,
    pub data_source: DataSource,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Limits {
    /// The windows that have a field of their own, by its name.
    #[serde(flatten)]
    pub own: BTreeMap<&'static str, Window>,
    /// All others, by identity.
    pub scoped: Vec<Window>,
}

/// A window is only told as far as it is known: a field that is absent is "no
/// signal", never 0.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub identity: String,
    pub label: String,
    pub group: String,
    /// From one reset to the next. Absent when nobody said it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_seconds: Option<i64>,
    /// Whether the provider says that of all the account's limits this is the one that holds
    /// it back now, and its own word for how full it is. Absent when only a session told of
    /// the window, as that hears neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    /// As it was last read. Everything that estimates is a field of its own.
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_in_seconds: Option<i64>,
    /// In points an hour over the past half hour, as the gate measures it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent_burn_percent_per_hour: Option<f64>,
    /// The same over the ten minutes up to the last reading.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_burn_percent_per_hour: Option<f64>,
    /// For how long it has been read without a gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading_coverage_seconds: Option<i64>,
    /// Never absent, and false while nothing forecasts: `dataSource.forecastFresh`
    /// tells the two apart.
    pub will_hit_limit: bool,
    pub sampled_at: Moment,
    pub sample_age_seconds: i64,
    /// It fell to nothing in the middle of this window while the moment of its reset stayed:
    /// it was reset early, and this is when it was first read low. Until that moment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_early_at: Option<Moment>,
    /// How full it likely is now, between readings: absent where there is no estimate.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub live: Option<Live>,
}

/// The live estimate of a window (`core/docs/live-estimate.md`): the last reading, and what was
/// spent here since at the points that each dollar took before. The first six are the Mac
/// app's, with the meanings they had there.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    /// The number to show: with `liveIsEstimate` the estimate cut to a tenth, never rounded
    /// up, so that its whole part is `liveWholePercentage`; without, the reading.
    pub live_percentage: f64,
    pub live_is_estimate: bool,
    /// The whole points the estimate reached: what the gate and the alerts judge.
    pub live_whole_percentage: f64,
    /// When the answer was made.
    pub live_as_of: Moment,
    /// `liveWholePercentage` less the reading, or less 0 after a reset.
    pub live_added_points: f64,
    /// Whose rates: `own`, `young` or `tier`. There can be new words.
    pub live_basis: String,
    /// When it stops on its own, with nothing new.
    pub live_until: Moment,
    /// The rule its rates are fitted by: `per-model`, `per-kind` or `pooled`. There can be new
    /// words.
    pub live_rule: String,
    /// Where the next reading will likely be, in whole points, four times in five.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_low_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_high_percent: Option<f64>,
}

impl Window {
    /// Sets the fields that count from `now`.
    #[must_use]
    pub fn at(mut self, now: UtcMs) -> Self {
        let until = self.resets_at.map(|at| seconds_between(now, at.0));
        self.resets_in_seconds = until;
        self.sample_age_seconds = seconds_between(self.sampled_at.0, now);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Cost {
    #[serde(rename = "todayUSD")]
    pub today: f64,
    /// Today and the six days before it.
    #[serde(rename = "weekUSD")]
    pub week: f64,
    /// Since the first of the month.
    #[serde(rename = "monthUSD")]
    pub month: f64,
    #[serde(rename = "allTimeUSD")]
    pub all_time: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodayTokens {
    pub today_input: u64,
    pub today_output: u64,
    pub today_cache_read: u64,
    /// Input and output. The cache is not in it and never was.
    pub today_total: u64,
}

/// How today compares with other days. Empty while nothing forecasts.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Pace {}

/// The session that was used last.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Running {
    pub project: String,
    pub project_path: String,
    #[serde(rename = "costUSD")]
    pub cost_usd: f64,
    /// Input and output, as [`TodayTokens::today_total`].
    pub tokens: u64,
    pub last_active_at: Moment,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSource {
    /// Where the newest reading of a limit came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sample_at: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_seconds: Option<i64>,
    /// Why there may be no newer one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
    /// Whether the forecasts in here are to be used. While it is false there are none,
    /// and their fields are absent.
    pub forecast_fresh: bool,
    /// For how long a change has been waiting to be read: 0 when none is, and absent
    /// when nobody watches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ingest_lag_seconds: Option<i64>,
    /// Ever, as `cost.allTimeUSD` is of all there is.
    #[serde(flatten)]
    pub understood: Understood,
}

impl Snapshot {
    pub fn new(now: UtcMs, account: Option<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(now),
            account,
            limits: Limits::default(),
            cost: Cost::default(),
            tokens: TodayTokens::default(),
            pace: Pace::default(),
            session: None,
            overage_usd: 0.0,
            data_source: DataSource::default(),
        }
    }

    /// The same, told a moment later.
    #[must_use]
    pub fn at(mut self, now: UtcMs) -> Self {
        self.generated_at = Moment(now);
        let limits = self.limits;
        self.limits = Limits {
            own: limits
                .own
                .into_iter()
                .map(|(field, window)| (field, window.at(now)))
                .collect(),
            scoped: limits
                .scoped
                .into_iter()
                .map(|window| window.at(now))
                .collect(),
        };
        let sampled = self.data_source.last_sample_at;
        self.data_source.age_seconds = sampled.map(|at| seconds_between(at.0, now));
        self
    }

    /// When windows end, and this is over for them.
    pub fn resets(&self) -> impl Iterator<Item = UtcMs> {
        let windows = self.limits.own.values().chain(&self.limits.scoped);
        windows.filter_map(|window| window.resets_at).map(|at| at.0)
    }
}
