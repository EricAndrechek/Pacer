//! How full each limit likely is now, between its readings (`core/docs/live-estimate.md`):
//! what the forecasts say of it, for `/v1/limits`.

use std::collections::BTreeMap;
use std::sync::Arc;

use pacer_api::{Live, Moment};
use pacer_domain::gate::Counts;
use pacer_domain::{ProviderId, UtcMs};
use pacer_engine::KnownAccounts;
use pacer_engine::limits::LimitNow;
use pacer_ports::{Forecasts, Kind, LiveAsk, LiveNow};

use super::Answers;

/// While a change waits so long to be taken in, what was spent is not all in: no estimate.
pub(super) const LAG_MOST_SECONDS: i64 = 60;

/// What the estimates of an answer are asked by: every kind of limit and the accounts, read
/// once for all the accounts that the answer shows.
pub(super) struct Asking<'a> {
    forecaster: &'a dyn Forecasts,
    kinds: BTreeMap<(ProviderId, String), Kind>,
    known: Arc<KnownAccounts>,
}

impl Answers<'_> {
    /// What the estimates of limits among `all` are asked by: none where nobody estimates, or
    /// while the requests are read late.
    pub(super) fn asking(&self, all: &[LimitNow]) -> Option<Asking<'_>> {
        let forecaster = self.keep.forecasts()?;
        if self.lag.is_some_and(|lag| lag > LAG_MOST_SECONDS) {
            return None;
        }
        Some(Asking {
            forecaster,
            kinds: self.kinds(all).ok()?,
            known: self.keep.accounts(self.store, self.now).ok()?,
        })
    }

    /// Of each of `shown`, its estimate: none where there is none.
    pub(super) fn lives(
        &self,
        asking: Option<&Asking<'_>>,
        shown: &[&LimitNow],
    ) -> Vec<Option<LiveNow>> {
        let now = self.now;
        let ask = |forecaster: &dyn Forecasts, kind: &Kind, asks: &[LiveAsk]| {
            forecaster.live(kind, asks, now)
        };
        self.asked_lives(asking, shown, None, ask)
    }

    /// Of each of `shown`, whether its estimate stands down for a reason of its own
    /// ([`Forecasts::live_down`]): not while the requests are read late, nor where nothing is
    /// known of it yet.
    pub(super) fn lives_down(&self, asking: Option<&Asking<'_>>, shown: &[&LimitNow]) -> Vec<bool> {
        let now = self.now;
        let ask = |forecaster: &dyn Forecasts, kind: &Kind, asks: &[LiveAsk]| {
            forecaster.live_down(kind, asks, now)
        };
        self.asked_lives(asking, shown, false, ask)
    }

    /// What `ask` says of each of `shown`, asked of its kind at once: `none` where it cannot
    /// be asked.
    fn asked_lives<T: Clone>(
        &self,
        asking: Option<&Asking<'_>>,
        shown: &[&LimitNow],
        none: T,
        ask: impl Fn(&dyn Forecasts, &Kind, &[LiveAsk]) -> Vec<T>,
    ) -> Vec<T> {
        let mut lives = vec![none; shown.len()];
        let Some(Asking {
            forecaster,
            kinds,
            known,
        }) = asking
        else {
            return lives;
        };
        if shown.is_empty() {
            return lives;
        }
        // Of each kind once, for all of its accounts that are shown.
        let mut asked: BTreeMap<&(ProviderId, String), Vec<(usize, LiveAsk)>> = BTreeMap::new();
        for (row, limit) in shown.iter().enumerate() {
            let reading = &limit.reading;
            let models = match &limit.window.counts {
                Counts::Everything => vec![],
                Counts::Models(models) => models.clone(),
                // Nobody knows which requests it counts.
                Counts::SomeModel => continue,
            };
            let key = (reading.provider.clone(), reading.identity());
            let Some((key, kind)) = kinds.get_key_value(&key) else {
                continue;
            };
            let account = reading.account.as_ref();
            let Some(holder) = kind
                .accounts
                .iter()
                .position(|it| it.account.as_ref() == account)
            else {
                continue;
            };
            let plan = account.and_then(|account| known.described.get(account)?.plan.clone());
            let ask = LiveAsk {
                holder,
                percent: limit.window.percent,
                read_at: self.last_said(limit).at,
                step: reading.step.map_or(1.0, |step| step * 100.0),
                resets: reading.resets,
                length_ms: limit.window.length_ms,
                models,
                plan,
            };
            asked.entry(key).or_default().push((row, ask));
        }
        for (key, rows) in asked {
            let (rows, asks): (Vec<usize>, Vec<LiveAsk>) = rows.into_iter().unzip();
            let said = ask(*forecaster, &kinds[key], &asks);
            for (row, live) in rows.into_iter().zip(said) {
                lives[row] = live;
            }
        }
        lives
    }
}

/// As `/v1/limits` has it, at `now`, while the requests are read `lag` seconds late. It is of
/// the moment up to which what was spent is in it: when the requests were taken in last, less
/// how late they were read. The gate pads for the climb since (L5).
pub(super) fn told(live: LiveNow, now: UtcMs, lag: Option<i64>) -> Live {
    let (low, high) = live.range.unzip();
    let late_ms = lag.unwrap_or(0).max(0).saturating_mul(1000);
    let as_of = UtcMs(live.fed.0.min(now.0).saturating_sub(late_ms));
    Live {
        live_percentage: live.percent,
        live_is_estimate: live.is_estimate,
        live_whole_percentage: live.whole,
        live_as_of: Moment(as_of),
        live_added_points: live.added,
        live_basis: live.basis,
        live_until: Moment(live.until),
        live_rule: live.rule,
        live_low_percent: low,
        live_high_percent: high,
    }
}
