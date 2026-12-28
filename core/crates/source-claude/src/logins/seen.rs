//! Whether the login in a file of Claude Code's is still the one that was there at the last
//! look, and since when it is.
//!
//! Somebody can sign in to another account while nobody looks, and whose the new login is
//! can be known much later, or never. So the work of the one before ends with the last look
//! at which it was there, and that of the new one begins when its file came. Between the two
//! nobody is known. What is remembered of a login for this is in a file ([`super::kept`]),
//! as the looks end with each daemon.

use pacer_domain::{AccountId, CLOCK_SLACK_MS, UtcMs};
use serde::{Deserialize, Serialize};

use super::file::{Login, Mark};

/// A switcher puts a login into its place, and then writes that into its log.
const AT_ONCE_MS: i64 = 5_000;
/// From a moment that something was told of to one that nothing can have been told of. What
/// follows something is told of the millisecond after it.
const ANEW_MS: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    There,
    /// Nobody may look since: limits were turned off, or its folder is another one.
    NotLooked,
    Gone,
}

/// One login, as it was when it was last looked at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    mark: Mark,
    state: State,
    /// The last look.
    at: UtcMs,
    /// The one before the last pause between two. If the clock was ahead since, this is the
    /// one that has a right date.
    before: Option<UtcMs>,
    /// Since when it is there, which is where its name goes once it is known.
    pub since: UtcMs,
    /// From when on nobody was known: before `since`, or since it is not there.
    pub nobody_from: Option<UtcMs>,
    pub account: Option<AccountId>,
    /// A switcher put it there, and its log says when the next one comes.
    pub is_switched: bool,
}

/// What an account switcher says of a login that it put there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switched {
    pub account: Option<AccountId>,
    pub at: UtcMs,
    /// Whether the login of the account before was there until then. Else nobody knows whose
    /// was.
    pub is_from_its: bool,
}

pub enum Look<'a> {
    /// Nobody may look.
    Closed,
    /// There is no login, or none that can be read.
    Gone,
    Login(&'a Login, Option<Switched>),
}

/// What time it is, and whether that can be.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    pub at: UtcMs,
    /// It was later before. So the clock was ahead then, or it is behind now.
    pub is_doubtful: bool,
}

impl Seen {
    pub fn is_there(&self) -> bool {
        self.state == State::There
    }

    pub fn is_gone(&self) -> bool {
        self.state == State::Gone
    }

    pub fn is_of(&self, id: &str) -> bool {
        self.is_there() && self.had(id)
    }

    /// Whether this was its token at the last look, wherever the login is now.
    pub fn had(&self, id: &str) -> bool {
        self.mark.id == id
    }

    /// Whether `login` is this one, so that what is known of the one is true of the other.
    pub fn is(&self, login: &Login) -> bool {
        self.mark.is(&login.mark)
    }

    /// Whether it was there at `at` for sure: a look after that found it, and it was there
    /// since before that.
    pub fn was_there(&self, at: UtcMs) -> bool {
        self.is_there() && self.since <= at && at <= self.at
    }

    /// Whether somebody is known from it until now.
    fn is_going_on(&self) -> bool {
        self.is_there() || (self.state == State::NotLooked && self.is_switched)
    }

    /// The server said whose it is.
    pub fn is_said(&mut self, account: &AccountId, now: UtcMs) {
        if self.account.as_ref().is_some_and(|known| known != account) {
            // It was taken for the one before. Since when it is not, nobody knows.
            self.nobody_from = Some(just_after(self.since));
            (self.since, self.is_switched) = (now, false);
        }
        self.account = Some(account.clone());
    }

    /// Takes in what a look found. Says whether there is something new in it.
    pub fn look(seen: &mut Option<Self>, look: Look, now: Now) -> bool {
        let state = match (look, seen.as_mut()) {
            (Look::Login(login, switched), Some(seen))
                if seen.is(login) && !seen.is_gone() && !seen.is_after(switched.as_ref()) =>
            {
                return !now.is_doubtful && seen.look_again(login, switched, now.at);
            }
            (Look::Login(login, switched), _) if !now.is_doubtful => {
                *seen = Some(Self::first(login, switched, seen.as_ref(), now.at));
                return true;
            }
            // No date can be given to a new one, so it is as if it was not there yet.
            (Look::Login(..) | Look::Gone, Some(_)) => State::Gone,
            (Look::Closed, Some(seen)) if seen.is_gone() => State::Gone,
            (Look::Closed, Some(_)) => State::NotLooked,
            (_, None) => return false,
        };
        seen.as_mut().is_some_and(|seen| seen.end(state, now))
    }

    /// A switch to the same one can have had others before it.
    fn is_after(&self, switched: Option<&Switched>) -> bool {
        switched.is_some_and(|switched| switched.at > self.at)
    }

    fn end(&mut self, state: State, now: Now) -> bool {
        let is_new = self.state != state;
        // Until the switcher says something else.
        let goes_on = state == State::NotLooked && self.is_switched;
        if self.is_going_on() && !goes_on {
            self.nobody_from = Some(just_after(self.last_look(now.at)));
        }
        self.state = state;
        if state == State::Gone && !now.is_doubtful {
            self.at = now.at;
        }
        is_new
    }

    /// The last look whose date can be right. Where none can, it is now that cannot be.
    fn last_look(&self, now: UtcMs) -> UtcMs {
        let looks = [Some(self.at), self.before, Some(self.since)];
        let mut looks = looks.into_iter().flatten();
        looks.find(|at| !is_later(*at, now)).unwrap_or(self.at)
    }

    /// The same one: also if nobody looked for a while.
    fn look_again(&mut self, login: &Login, switched: Option<Switched>, now: UtcMs) -> bool {
        let before = self.clone();
        if is_later(now, self.at) {
            self.before = Some(self.at);
        }
        self.at = now;
        self.mark.clone_from(&login.mark);
        if !self.is_there() {
            (self.state, self.nobody_from) = (State::There, None);
        }
        // Its log can have the switch only after the file was there.
        let is_its = |it: &Switched| it.at.0 + AT_ONCE_MS >= self.since.0;
        if let Some(switched) = switched.filter(is_its)
            && (self.account.is_none() || self.account == switched.account)
        {
            self.is_switched = true;
            self.account = switched.account;
        }
        (&self.state, &self.account, self.is_switched)
            != (&before.state, &before.account, before.is_switched)
    }

    fn first(login: &Login, switched: Option<Switched>, last: Option<&Self>, now: UtcMs) -> Self {
        // One from before the last look is of somebody who was there then, or before.
        let is_new = |at: UtcMs| last.is_none_or(|last| at.0 + AT_ONCE_MS >= last.at.0);
        let switched = switched.filter(|switched| is_new(switched.at));
        // The same is true of a file, which can have been somewhere else. Then, and when it
        // is from later than now, its date says nothing.
        let is_dated = last.is_none_or(|last| login.since > last.at);
        let is_dated = is_dated && !is_later(login.since, now);
        let since = match &switched {
            Some(switched) => switched.at,
            None if is_dated => login.since,
            None => now,
        };
        let nobody_from = last.and_then(|last| {
            let ends = just_after(last.last_look(now));
            // The log has the switches while nobody looked, and nothing else.
            let is_told = last.is_switched || !is_later(since, last.at);
            // One that signs in anew to the account that was there leaves nobody in between.
            let is_from_its = switched.as_ref().is_some_and(|it| {
                it.is_from_its || (it.account.is_some() && it.account == last.account)
            });
            match last.is_going_on() {
                false => last.nobody_from,
                true if is_from_its && is_told => None,
                true => Some(ends),
            }
        });
        // It was away, and the same one is back.
        let known = last.filter(|last| last.is(login));
        let known = known.and_then(|last| last.account.clone());
        Self {
            mark: login.mark.clone(),
            state: State::There,
            at: now,
            before: None,
            since: since.min(now),
            nobody_from: nobody_from.filter(|from| *from < since),
            is_switched: switched.is_some(),
            account: switched.and_then(|it| it.account).or(known),
        }
    }

    /// The clock is right, and was not for a while.
    pub fn set_right(&mut self, now: UtcMs) {
        // When the last looks were nobody can say. The same login is looked at again at once.
        self.at = self.last_look(now).min(now);
        // The store can have put back what was told of it, and what is told of the same moment
        // again goes where that is.
        self.since = UtcMs(self.since.0.saturating_add(ANEW_MS)).min(now);
        self.before = self.before.filter(|at| *at <= now);
        self.nobody_from = self.nobody_from.filter(|at| *at <= now);
    }
}

/// Whether a login that is there since `since` came right before what a switcher wrote down at
/// `switched`. One that came after that is somebody else's doing. `since` can be up to a second
/// late, as the keychain has no parts of one ([`super::keychain::surely_by`]).
pub fn is_right_before(since: UtcMs, switched: UtcMs) -> bool {
    (-AT_ONCE_MS..1000).contains(&(since.0 - switched.0))
}

pub fn is_later(at: UtcMs, than: UtcMs) -> bool {
    at.0 > than.0.saturating_add(CLOCK_SLACK_MS)
}

pub fn just_after(at: UtcMs) -> UtcMs {
    UtcMs(at.0.saturating_add(1))
}
