//! The tokens that limits are asked for with, at `/v1/tokens`. The errand that asks says at
//! each look how they stand, and takes in what somebody added or took away: only it changes
//! what is asked with. Whoever adds one waits for that, a few seconds at most.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pacer_api::{HeldToken, Moment, SCHEMA_VERSION, TokenAdded, TokenRemoved, Tokens, public_id};
use pacer_daemon::{Refusal, TokenDesk};
use pacer_domain::{UtcMs, WriterId};
use pacer_platform_native::SystemClock;
use pacer_ports::{Clock, Secret, Store, Web};
use pacer_source_claude::{Added, Asking, Checked, Outcome, TokenRow, check, id_of_token};

use super::Thing;

/// The same as for the server: once in five minutes with one token at most, also when it
/// is added again and again.
const APART: i64 = 5 * 60 * 1000;

/// For the errand to look, which it does every five seconds when nothing keeps it.
const WAIT: Duration = Duration::from_secs(10);

/// What the errand is to do at its next look.
pub enum Change {
    Add(Added),
    Remove(String),
}

/// What the errand and those who ask at `/v1/tokens` share.
#[derive(Default)]
pub struct Shared {
    state: Mutex<State>,
    looked: Condvar,
}

#[derive(Default)]
struct State {
    at: Option<UtcMs>,
    /// Whether limits were asked for at that look.
    asks: bool,
    rows: Vec<HeldToken>,
    changes: Vec<Change>,
    /// Of the changes, how many were given and how many done.
    given: u64,
    done: u64,
    /// When each was last asked with here, to be added.
    checked: BTreeMap<String, UtcMs>,
    /// And by the errand, as `limits-asked.json` has it: also before a restart, and those
    /// that were taken away.
    asked: BTreeMap<String, UtcMs>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the errand: what is to be done now.
    pub fn changes(&self) -> Vec<Change> {
        std::mem::take(&mut self.state().changes)
    }

    /// For the errand, after it did what [`Shared::changes`] gave it and looked.
    pub fn looked(&self, asking: &Asking, asks: bool, now: UtcMs, done: usize) {
        let rows = asking
            .tokens(now)
            .into_iter()
            .map(|row| held(&row, asks))
            .collect();
        let asked = asking.asked_since(UtcMs(now.0 - APART));
        let mut state = self.state();
        state.done += done as u64;
        (state.at, state.asks, state.rows) = (Some(now), asks, rows);
        state.asked = asked;
        drop(state);
        self.looked.notify_all();
    }

    /// Gives it to the errand, and says whether it was done in time.
    fn give(&self, change: Change) -> bool {
        let mut state = self.state();
        state.changes.push(change);
        state.given += 1;
        let ticket = state.given;
        let waited = self
            .looked
            .wait_timeout_while(state, WAIT, |state| state.done < ticket);
        let (state, _) = waited.unwrap_or_else(PoisonError::into_inner);
        state.done >= ticket
    }
}

pub struct Desk {
    pub shared: Arc<Shared>,
    pub store: Arc<dyn Store>,
    pub web: Option<Box<dyn Web>>,
    pub writer: WriterId,
}

impl TokenDesk for Desk {
    fn list(&self) -> Tokens {
        let state = self.shared.state();
        Tokens {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(state.at.unwrap_or_else(|| SystemClock.now())),
            can_add: self.web.is_some() && state.asks,
            tokens: state.rows.clone(),
        }
    }

    fn add(&self, token: Secret) -> Result<(TokenAdded, u16), Refusal> {
        let id = id_of_token(token.expose())
            .map_err(|why| Refusal::new(400, format!("Nothing was added: that is {why}.")))?;
        let now = SystemClock.now();
        let added = |token: HeldToken, is_kept: bool| TokenAdded {
            schema_version: SCHEMA_VERSION,
            is_kept,
            token,
        };
        {
            let mut state = self.shared.state();
            if let Some(row) = state.rows.iter().find(|row| row.fingerprint == id) {
                let is_kept = row.is_kept || !row.is_removable;
                return Ok((added(row.clone(), is_kept), 200));
            }
            if self.web.is_none() {
                return Err(Refusal::new(
                    409,
                    "Nothing was added: this Pacer was built without the code that asks \
                     servers.",
                ));
            }
            if !state.asks || !Thing::Limits.is_on(self.store.as_ref()) {
                return Err(Refusal::new(
                    409,
                    "Nothing was added: limits are not asked for (`pacer online limits on`).",
                ));
            }
            state.checked.retain(|_, at| now.0 - at.0 < APART);
            let last = [state.checked.get(&id), state.asked.get(&id)];
            let last = last.into_iter().flatten().max().copied();
            if let Some(at) = last.filter(|at| now.0 - at.0 < APART) {
                let wait = (APART - (now.0 - at.0) + 999) / 1000;
                return Err(Refusal::new(
                    429,
                    format!(
                        "Nothing was added: it was asked with a moment ago, and is asked with \
                         once in five minutes at most. Try again in {wait} seconds."
                    ),
                ));
            }
            state.checked.insert(id.clone(), now);
        }
        let web = self
            .web
            .as_deref()
            .ok_or_else(|| Refusal::new(409, "No network code."))?;
        let added_one = match check(web, &token, &self.writer, now) {
            Checked::Answered(added) => added,
            refused => return Err(refusal(&refused)),
        };
        let first = row_of(&added_one);
        let is_kept = self.shared.give(Change::Add(added_one));
        let state = self.shared.state();
        let row = state.rows.iter().find(|row| row.fingerprint == id);
        let row = row.cloned().filter(|_| is_kept).unwrap_or(first);
        Ok((added(row, is_kept), if is_kept { 200 } else { 202 }))
    }

    fn remove(&self, start: &str) -> Result<(TokenRemoved, u16), Refusal> {
        let is_fingerprint = !start.is_empty()
            && start.len() <= 12
            && start.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_fingerprint {
            return Err(Refusal::new(
                400,
                "A token is taken away by its fingerprint, or the beginning of it: twelve hex \
                 digits, as `pacer tokens` shows them.",
            ));
        }
        let state = self.shared.state();
        let mut all = state
            .rows
            .iter()
            .filter(|row| row.fingerprint.starts_with(start));
        let (Some(row), None) = (all.next(), all.next()) else {
            let is_any = state
                .rows
                .iter()
                .any(|row| row.fingerprint.starts_with(start));
            return Err(match is_any {
                true => Refusal::new(
                    400,
                    "More than one token has a fingerprint that begins so. Give more of it.",
                ),
                false => Refusal::new(
                    404,
                    "No token that Pacer knows has a fingerprint that begins so. `pacer tokens` \
                     lists them.",
                ),
            });
        };
        if !row.is_removable {
            return Err(Refusal::new(409, elsewhere(row.source)));
        }
        let fingerprint = row.fingerprint.clone();
        drop(state);
        let is_done = self.shared.give(Change::Remove(fingerprint.clone()));
        let removed = TokenRemoved {
            schema_version: SCHEMA_VERSION,
            fingerprint,
            is_done,
        };
        Ok((removed, if is_done { 200 } else { 202 }))
    }
}

fn elsewhere(source: &str) -> String {
    let (whose, how) = match source {
        "claude-swap" => ("claude-swap's", "`cswap` takes it away"),
        _ => ("Claude Code's own", "you sign out of Claude Code"),
    };
    format!(
        "That one is {whose}, and Pacer asks with it while it is there. It goes when {how}; \
         a copy that Pacer kept goes with it."
    )
}

/// Why it was not added. Never with any of what the server said: that could have the
/// token in it.
fn refusal(checked: &Checked) -> Refusal {
    let (status, text) = match checked {
        Checked::Answered(_) => (200, String::new()),
        Checked::NoToken(why) => (400, format!("Nothing was added: that is {why}.")),
        Checked::RequestsOnly => (
            422,
            "That token is for requests only, as `claude setup-token` makes them: Anthropic does \
             not tell it the limits, so it cannot give readings. It was not kept."
                .to_owned(),
        ),
        Checked::NotAccepted => (
            422,
            "Anthropic did not accept that token: it ended, or it was signed out. It was not \
             kept."
                .to_owned(),
        ),
        Checked::TooOften => (
            429,
            "Anthropic says that it was asked too often with that token. It was not kept; try \
             again in a few minutes."
                .to_owned(),
        ),
        Checked::Refused(status) => (
            502,
            format!("Anthropic answered with status {status}. The token was not kept."),
        ),
        Checked::NoNetwork => (
            502,
            "Anthropic could not be reached, so the token was not kept.".to_owned(),
        ),
        Checked::NotUnderstood => (
            502,
            "Anthropic's answer was not understood, so the token was not kept.".to_owned(),
        ),
    };
    Refusal::new(status, text)
}

/// Until the errand has looked.
fn row_of(added: &Added) -> HeldToken {
    HeldToken {
        fingerprint: added.id().to_owned(),
        account: added.account.as_ref().map(|it| public_id(it).to_owned()),
        plan: None,
        source: "added",
        is_kept: false,
        is_removable: true,
        ends_at: None,
        last_answer: Some(word(Outcome::Answered)),
        last_asked_at: Some(Moment(added.at)),
        next_ask_at: Some(Moment(UtcMs(added.at.0 + APART))),
        switcher_answered_at: None,
    }
}

/// While limits are not asked for, none is asked with next.
fn held(row: &TokenRow, asks: bool) -> HeldToken {
    HeldToken {
        fingerprint: row.id.clone(),
        account: row.account.as_ref().map(|it| public_id(it).to_owned()),
        plan: row.plan.clone(),
        source: row.source.word(),
        is_kept: row.is_kept,
        is_removable: row.is_removable,
        ends_at: row.until.map(Moment),
        last_answer: row.last.map(|last| word(last.outcome)),
        last_asked_at: row.last.map(|last| Moment(last.at)),
        next_ask_at: row.next.filter(|_| asks).map(Moment),
        switcher_answered_at: row.switcher_answered.map(Moment),
    }
}

fn word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Answered => "answered",
        Outcome::NoNetwork => "no-network",
        Outcome::Refused => "refused",
        Outcome::TooOften => "too-often",
        Outcome::SignedOut => "signed-out",
        Outcome::NotUnderstood => "not-understood",
    }
}

#[cfg(test)]
mod tests;
