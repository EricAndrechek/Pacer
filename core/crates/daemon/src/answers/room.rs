//! Every limit as the gate judges it now, for the file that paused sessions wait on
//! (`crate::room`; `core/docs/gate.md`, "A wait with no process").

use pacer_api::{public_id, seconds_between};
use pacer_domain::UtcMs;
use pacer_domain::gate::{Live, Window};
use pacer_engine::limits::LimitNow;
use pacer_ports::StoreResult;

use super::Answers;

/// What the gate would judge: the windows of every login, and the login the machine is on.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Judged {
    pub windows: Vec<Window>,
    /// The login of this computer, as the windows name it. `None` when nobody knows.
    pub active: Option<String>,
    /// When the first refusal that did not say how long it stands is over
    /// ([`LimitNow::refusal_ends`]).
    pub refusal_ends: Option<UtcMs>,
}

impl Answers<'_> {
    /// Each window as `pacer gate` has it beside this daemon: how long ago it was read is when
    /// it was said last, also where nobody stored that again, and a live estimate is judged
    /// instead of a recent reading (L5), as the gate reads both from `/v1/limits`. Of every
    /// window, as there: one read under any limit can be over it by its estimate.
    pub(crate) fn judged(&self) -> StoreResult<Judged> {
        let all = self.keep.limits(self.store, self.now)?;
        let every: Vec<&LimitNow> = all.iter().collect();
        let asking = self.asking(&all);
        // In the order of `all`.
        let lives = self.lives(asking.as_ref(), &every);
        let mut windows = Vec::with_capacity(all.len());
        for (limit, live) in all.iter().zip(lives) {
            let mut window = limit.window.clone();
            let said = seconds_between(self.last_said(limit).at, self.now);
            window.read_ago = window.read_ago.map(|ago| ago.min(said));
            if let Some(live) = live {
                let told = super::live::told(live, self.now, self.lag);
                let age = (self.now.0 - told.live_as_of.0.0).div_euclid(1000).max(0);
                let live = Live {
                    reading: window.percent,
                    estimate: told.live_is_estimate.then_some(told.live_percentage),
                    basis: Some(told.live_basis),
                    age,
                };
                window.judge_live(live, told.live_whole_percentage);
            }
            windows.push(window);
        }
        let accounts = self.keep.accounts(self.store, self.now)?;
        // Who signed in on this computer, as far as that is known: a session that goes along
        // with that login moves with it. The account that answered last is another one at
        // each answer where sessions work on several.
        let current = accounts.current().filter(|current| current.since.is_some());
        let active = current.map(|current| {
            let of = |limit: &&LimitNow| limit.reading.account.as_ref() == Some(&current.account);
            // The name the windows go by; one without any is known by its public id.
            let named = all
                .iter()
                .find(of)
                .map(|limit| limit.window.account.clone());
            named.unwrap_or_else(|| public_id(&current.account).to_owned())
        });
        Ok(Judged {
            windows,
            active,
            refusal_ends: all.iter().filter_map(|limit| limit.refusal_ends).min(),
        })
    }
}
