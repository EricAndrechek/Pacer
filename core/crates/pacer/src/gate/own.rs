//! The model of a wait that nobody named one to: the one that its session's own thread asked last
//! (W4). A subagent's request says nothing of it, and nor does silence: a thread that is stopped
//! asks nothing. Where nobody can say it, the model stays as it was found when the wait began.

use pacer_domain::gate::{Counts, Stop, Wait, pause};

use super::Gate;
use super::known::{Session, Trouble};
use super::sight::{Sight, is_any_window};
use super::wait::model_of;

/// For how long a wait looks for the request that it was begun by before it tells of a pause that
/// hangs on the model, as a gate does: a daemon stores it five seconds late at the most.
const LOOK_MS: i64 = 6_000;

impl Gate<'_> {
    /// From now on, as this is a wait with what it takes over from the gate before.
    pub fn go_by_own_model(&mut self) {
        self.by_own_model = self.goes_by_own_model();
        if self.by_own_model {
            let session = self.find_session();
            self.find_own_model(&session);
        }
    }

    pub fn goes_by_own_model(&self) -> bool {
        self.settings.auto && is_any_window(&self.settings.window)
    }

    pub fn find_own_model(&mut self, session: &Session) {
        let Some(own) = session.own_model.as_ref().filter(|_| self.by_own_model) else {
            return;
        };
        match session.last_model {
            // Silence changes nothing, not even the words for it.
            Some(_) if self.settings.model == *own => {}
            Some(_) => self.settings.go_by_the_last(own),
            None => self.settings.go_by(std::slice::from_ref(own)),
        }
    }

    /// Tells `wait` which model `sight` is judged by: a pause for the limit of another is over.
    pub fn judge_by_model(&self, wait: &mut Wait, sight: &Sight) {
        let model = self.settings.model();
        wait.judges_by(&self.settings.model, |stop: &Stop| {
            let mut windows = sight.all.windows.iter();
            let window = windows.find(|window| window.is(&stop.account, &stop.id));
            let by_id = || Counts::of(model_of(&stop.id));
            model.is_bound_by(&window.map_or_else(by_id, |window| window.counts.clone()))
        });
    }

    /// The limits for a wait. Where it would now tell what hangs on a model alone, as `tells`
    /// says, and no request of now has told that model, it looks for one first. When Pacer answers
    /// no more meanwhile, by what is known.
    pub fn read_for(&mut self, tells: impl Fn(&Self, &Sight) -> bool) -> Result<Sight, Trouble> {
        let mut sight = self.read()?;
        let until = self.io.now().0 + LOOK_MS;
        while self.awaits_own_request(&sight) && tells(self, &sight) {
            let left = until - self.io.now().0;
            // Not for longer when the clock is set back.
            if !(1..=LOOK_MS).contains(&left) {
                break;
            }
            self.rest((left + 999) / 1000, None);
            match self.read_in(1) {
                Ok(new) => sight = new,
                Err(_) => break,
            }
        }
        Ok(sight)
    }

    /// Whether a request that is on its way can still say otherwise. Not where nobody stores it or
    /// could tell whose it is, and not for a limit that stops every model.
    fn awaits_own_request(&mut self, sight: &Sight) -> bool {
        let session = &sight.session;
        let is_new = session.models.is_empty() && self.session_id().is_some();
        let can_come = match (&session.own_model, &session.last_model) {
            (Some(_), last) => last.is_some(),
            (None, last) => last.is_none() && is_new,
        };
        let is_every = |counts: &Counts| *counts == Counts::Everything;
        self.by_own_model
            && can_come
            && self.known.stores_requests()
            && self.is_full(sight, |counts| !is_every(counts))
            && !self.is_full(sight, is_every)
            && self.login_ahead_of_wait(sight).is_none()
    }

    /// Whether a look at `sight` would begin a pause, or end the wait at its first look.
    pub fn would_tell(&self, wait: &Wait, sight: &Sight, is_first: bool) -> bool {
        let mut next = wait.clone();
        let ends = self.look_with(&mut next, sight, None).end.is_some();
        let is_held = |stop: &Stop| wait.held().is_some_and(|held| held.stop.is(stop));
        (is_first && ends) || next.held().is_some_and(|held| !is_held(&held.stop))
    }

    /// Whether a limit stops the work now.
    pub fn is_stopped(&self, sight: &Sight) -> bool {
        pause(&sight.binding, self.settings.bar()).is_some()
    }
}
