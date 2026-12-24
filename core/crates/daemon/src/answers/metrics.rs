//! `/metrics`: the names, labels and units of the app, and its words for what they mean.
//! Without those that tell of a forecast, or of the app itself.

use std::collections::BTreeMap;

use pacer_api::{Account, Limits, Live, Metrics, UNATTRIBUTED, Window};
use pacer_domain::{AccountId, UtcMs};
use pacer_ports::{Dim, StoreResult};

use super::accounts::fallback_name;
use super::{Answers, Whose};

const USED: &str = "Current rate-limit utilization (0–1).";
const RESETS: &str = "Seconds until the rate-limit window resets.";
const RECENT: &str = "Measured burn in percentage points of the window per hour: the last 30 minutes, \
    or the last whole-point ticks (up to a tenth of the window back) when those 30 minutes rose \
    under 2 points.";
const SHORT: &str = "Measured burn over the last 10 minutes of readings, in percentage points of the \
    window per hour: first to last up to the newest reading, in one cycle. Absent when those \
    readings span under 5 minutes or rose under 2 points. Above recent_burn while usage surges.";
const COVERED: &str = "How long this window has been read without a gap (two polls over 30 minutes \
    apart), back to how far the burn reads (30 minutes on a session window, 16.8 h on a weekly \
    one). Under 5 minutes there is no measured recent_burn yet: the account has just come back.";
const READ: &str = "Age of the reading behind used_ratio when this was built; usage has kept moving \
    since.";
const LIVE_USED: &str = "Live utilization (0–1) as Pacer shows it: when live_estimate is 1, \
    used_ratio plus the spend since that reading at the fitted rates, cut to a thousandth, capped at \
    1; when 0, used_ratio itself.";
const LIVE_WHOLE: &str = "live_used_ratio cut to whole points (0–1): what the pacing gate and \
    threshold alerts judge.";
const LIVE_ESTIMATE: &str = "1 when live_used_ratio is an estimate, 0 when it is the reading \
    (nothing counted spent since).";
const LIVE_BASIS: &str = "What live_used_ratio's rates rest on; value is always 1. `basis` is own \
    (this login's fit on 24+ fitted hours), young (its fit on fewer) or tier (other logins' rates \
    on the same plan).";
const LIVE_AGE: &str = "Age of live_used_ratio: seconds since the spend behind it was read.";
const COST: &str = "Claude Code spend in USD by period.";
const TOKENS: &str = "Today's token counts by kind.";
const OVERAGE: &str = "Current max-plan overage in USD.";
const AGE: &str = "Age of the most recent rate-limit sample, in seconds.";
const FORECAST: &str = "1 if a fresh engine projection backs the forecast metrics, else 0.";
const LAG: &str = "Seconds the oldest unread transcript change has waited to be ingested; 0 when \
    caught up.";
const MODEL_COST: &str = "Today's spend per model in USD.";
const MODEL_TOKENS: &str = "Today's token counts per model by kind.";
const ACCOUNT_COST: &str = "Today's spend per account in USD.";
const ACCOUNT_TOKENS: &str = "Today's token counts per account by kind.";
const ACCOUNT_INFO: &str = "Account identity; value is always 1. `active` marks the login whose rate \
    limits pacer_rate_limit_* describe; `plan` is the subscription Anthropic reports for it.";
const SESSIONS: &str = "Sessions that produced a turn on this account in the last 5 minutes.";
const UP: &str = "Always 1 while the Pacer API is responding.";
const BUILD: &str = "Pacer build info; value is always 1.";

impl Answers<'_> {
    /// Of every account, but with `whose` only that one's limits.
    pub fn metrics(&self, whose: Option<&Whose>) -> StoreResult<Metrics> {
        let mut metrics = Metrics::default();
        let accounts = self.accounts()?.accounts;
        let known = self.keep.accounts(self.store, self.now)?;
        let current = known.current().map(|current| &current.account);
        let limits = self.keep.limits(self.store, self.now)?;
        let asked: Vec<_> = known
            .heard
            .keys()
            .filter(|id| match whose {
                Some(Whose::Account(asked)) => asked == *id,
                Some(Whose::Nobody) => false,
                None => true,
            })
            .collect();
        let place = |id: &AccountId| {
            let id = pacer_api::public_id(id);
            accounts.iter().position(|account| account.id == id)
        };
        let mut asked: Vec<_> = asked.into_iter().map(|id| (place(id), id)).collect();
        asked.sort();
        // No metric tells of a reset that came early.
        let early = BTreeMap::new();
        let asking = self.asking(&limits);
        for (_, id) in &asked {
            let (its, _) = self.limits_of(&limits, Some(id), &early, asking.as_ref());
            add_limits(&mut metrics, &its, Some(pacer_api::public_id(id)), self.now);
        }
        let (own, source) = self.limits_of(&limits, current, &early, asking.as_ref());
        if asked.is_empty() {
            add_limits(&mut metrics, &own, None, self.now);
        }

        let (cost, tokens) = self.costs(None)?;
        for (period, dollars) in [
            ("today", cost.today),
            ("week", cost.week),
            ("month", cost.month),
            ("all_time", cost.all_time),
        ] {
            metrics.add("pacer_cost_usd", COST, &[("period", period)], dollars);
        }
        for (kind, count) in [
            ("input", tokens.today_input),
            ("output", tokens.today_output),
            ("cache_read", tokens.today_cache_read),
        ] {
            metrics.add("pacer_tokens", TOKENS, &[("kind", kind)], number(count));
        }
        let overage = self.overage_usd(current)?;
        metrics.add("pacer_overage_usd", OVERAGE, &[], overage);
        if let Some(age) = source.age_seconds {
            metrics.add("pacer_data_age_seconds", AGE, &[], seconds(age));
        }
        let is_fresh = f64::from(u8::from(source.forecast_fresh));
        metrics.add("pacer_forecast_fresh", FORECAST, &[], is_fresh);
        if let Some(lag) = self.lag {
            metrics.add("pacer_ingest_lag_seconds", LAG, &[], seconds(lag));
        }

        let today = self.today();
        let models = self.daily(Some(1), None)?.rows.into_iter();
        for row in models.filter(|row| row.in_progress) {
            let model = ("model", &*row.model);
            metrics.add("pacer_model_cost_usd", MODEL_COST, &[model], row.cost_usd);
            let counts = [row.input, row.output, row.cache_read];
            add_tokens(
                &mut metrics,
                "pacer_model_tokens",
                MODEL_TOKENS,
                model,
                counts,
            );
        }
        if accounts.len() > 1 {
            let used = self.days(None, Dim::Account, Some(today), None)?;
            for account in &accounts {
                let its = used.iter().find(|(day, id, _)| {
                    let id = id.as_deref().map(AccountId::new);
                    let id = id.as_ref().map_or(UNATTRIBUTED, pacer_api::public_id);
                    *day == today && id == account.id
                });
                let its = its.map(|(_, _, usage)| *usage).unwrap_or_default();
                let of = ("account", &*account.id);
                let dollars = pacer_api::usd(its.cost.all());
                metrics.add("pacer_account_cost_usd", ACCOUNT_COST, &[of], dollars);
                let tokens = &its.tokens;
                let counts = [tokens.input, tokens.output, tokens.cache_read].map(|it| it.sum);
                add_tokens(
                    &mut metrics,
                    "pacer_account_tokens",
                    ACCOUNT_TOKENS,
                    of,
                    counts,
                );
            }
            for account in &accounts {
                add_account(&mut metrics, account);
            }
        }

        metrics.add("pacer_up", UP, &[], 1.0);
        metrics.add("pacer_build_info", BUILD, &[("version", self.version)], 1.0);
        Ok(metrics)
    }
}

fn add_limits(metrics: &mut Metrics, limits: &Limits, account: Option<&str>, now: UtcMs) {
    for window in limits.own.values().chain(&limits.scoped) {
        let mut labels: Vec<_> = account.map(|id| ("account", id)).into_iter().collect();
        labels.push(("window", &window.identity));
        add_window(metrics, window, &labels);
        if let Some(live) = &window.live {
            add_live(metrics, live, &labels, now);
        }
    }
}

/// The app's five, beside the reading they start from, which they leave as it is.
fn add_live(metrics: &mut Metrics, live: &Live, labels: &[(&str, &str)], now: UtcMs) {
    let used = live.live_percentage / 100.0;
    metrics.add("pacer_rate_limit_live_used_ratio", LIVE_USED, labels, used);
    let whole = live.live_whole_percentage / 100.0;
    metrics.add(
        "pacer_rate_limit_live_whole_ratio",
        LIVE_WHOLE,
        labels,
        whole,
    );
    let estimate = f64::from(u8::from(live.live_is_estimate));
    metrics.add(
        "pacer_rate_limit_live_estimate",
        LIVE_ESTIMATE,
        labels,
        estimate,
    );
    let mut with_basis = labels.to_vec();
    with_basis.push(("basis", live.live_basis.as_str()));
    metrics.add(
        "pacer_rate_limit_live_basis_info",
        LIVE_BASIS,
        &with_basis,
        1.0,
    );
    let age = (now.0 - live.live_as_of.0.0).div_euclid(1000).max(0);
    metrics.add(
        "pacer_rate_limit_live_age_seconds",
        LIVE_AGE,
        labels,
        seconds(age),
    );
}

fn add_window(metrics: &mut Metrics, window: &Window, labels: &[(&str, &str)]) {
    let mut add = |name, help, value: Option<f64>| {
        if let Some(value) = value {
            metrics.add(name, help, labels, value);
        }
    };
    add(
        "pacer_rate_limit_used_ratio",
        USED,
        Some(window.used_percent / 100.0),
    );
    let resets = window.resets_in_seconds.map(seconds);
    add("pacer_rate_limit_reset_seconds", RESETS, resets);
    let recent = window.recent_burn_percent_per_hour;
    add(
        "pacer_rate_limit_recent_burn_percent_per_hour",
        RECENT,
        recent,
    );
    let short = window.short_burn_percent_per_hour;
    add("pacer_rate_limit_short_burn_percent_per_hour", SHORT, short);
    let covered = window.reading_coverage_seconds.map(seconds);
    add("pacer_rate_limit_coverage_seconds", COVERED, covered);
    let age = Some(seconds(window.sample_age_seconds));
    add("pacer_rate_limit_sample_age_seconds", READ, age);
}

/// `counts` are what went in, what came out and what was read from a cache.
fn add_tokens(
    metrics: &mut Metrics,
    name: &'static str,
    help: &'static str,
    of: (&str, &str),
    counts: [u64; 3],
) {
    for (kind, count) in std::iter::zip(["input", "output", "cache_read"], counts) {
        metrics.add(name, help, &[of, ("kind", kind)], number(count));
    }
}

fn add_account(metrics: &mut Metrics, account: &Account) {
    // This is sent to servers of others as a rule, and an organization can be called by the
    // address of who made it, as a person can call an account.
    let usual = fallback_name(&account.id);
    let given = Some(&account.display_name).filter(|name| **name != usual);
    let mut names = given.into_iter().chain(&account.organization_name);
    let name = names.find(|name| !name.is_empty() && !name.contains('@'));
    let plan = account.plan.as_ref().or(account.subscription_type.as_ref());
    let unknown = |word: Option<&String>| word.map_or("unknown", String::as_str).to_owned();
    let labels = [
        ("account", &*account.id),
        ("name", name.unwrap_or(&usual)),
        ("plan", &unknown(plan)),
        ("tier", &unknown(account.rate_limit_tier.as_ref())),
        ("active", if account.is_active { "true" } else { "false" }),
    ];
    metrics.add("pacer_account_info", ACCOUNT_INFO, &labels, 1.0);
    #[allow(clippy::cast_precision_loss)] // sessions at once
    let sessions = account.active_sessions as f64;
    let of = [("account", &*account.id)];
    metrics.add("pacer_account_active_sessions", SESSIONS, &of, sessions);
}

#[allow(clippy::cast_precision_loss)] // past nine quadrillion tokens
fn number(count: u64) -> f64 {
    count as f64
}

#[allow(clippy::cast_precision_loss)] // in ages of the universe
fn seconds(count: i64) -> f64 {
    count as f64
}
