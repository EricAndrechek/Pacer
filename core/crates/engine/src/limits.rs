//! Which limits there are now, how full, how fast they fill, and whose they are: one
//! answer, for the commands that judge them ([`pacer_domain::gate`]) and for whoever
//! shows them.
//!
//! All of it comes from what the store holds. Nobody can be asked for the level now, so
//! what is here is what some session was told last, and an answer says how old that is.

mod elsewhere;
mod logins;
mod owners;
mod windows;

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::gate::{Window, same_login};
use pacer_domain::{
    AccountId, AccountLink, LimitReading, ProviderId, SLOT_MS, SessionId, Slot, SlotSpan,
    UNDER_WAY_MS, UtcMs, WriterId,
};
use pacer_ports::{Dim, Filter, Grain, Mark, OwnRequest, StoreResult, UsageQuery, Views};

use crate::sessions::accounts_since;
pub use elsewhere::{Levels, levels_elsewhere};
use logins::Whose;
pub use owners::Owners;
pub use windows::{Believed, LimitNow, heard_after, levels, levels_after};

/// Whoever worked within this time is taken to be at it still.
const LATELY_MS: i64 = SLOT_MS;

/// The question, and what is known besides the store.
pub struct Asked<'a> {
    pub views: &'a dyn Views,
    pub agent: &'a ProviderId,
    /// What tells the requests that helpers of a session made from its own. Empty where nobody
    /// knows that of the agent.
    pub marks: &'a [Mark],
    /// This machine, as its store is called.
    pub here: &'a WriterId,
    pub now: UtcMs,
    /// The login that an account switcher says the machine is on.
    pub switched_to: Option<&'a str>,
    /// As of `now`.
    pub owners: &'a Owners,
    /// Of the program that asks for its session, if it says so.
    pub began: Option<&'a Began>,
    /// That program says that it has a login of its own, as by a token in its environment, or one
    /// from another folder than the machine's: no change of the machine's takes it along.
    pub has_own: bool,
}

/// The beginning of a program that runs a session. One that was ended and is resumed is
/// another program: it has the login that was there when it began, whatever the session was
/// heard on before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Began {
    pub at: UtcMs,
    /// Whose its login is, where that is sure.
    pub login: Option<AccountId>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    /// By login, and the shortest first.
    pub windows: Vec<Window>,
    /// Every login that is known, with limits or without.
    pub logins: Vec<Login>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    /// Without its realm. Empty for the one that nothing named.
    pub account: String,
    /// Empty when nobody knows.
    pub plan: String,
    /// The machine is signed in with it.
    pub active: bool,
    /// How many work with it now: those whose last request is counted for it.
    pub sessions: usize,
}

/// What is known of one session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Session {
    /// Who pays for its next request.
    pub account: Option<String>,
    /// Since when the machine has been on that login. `None` for a session with a
    /// login of its own, which no switch moves.
    pub since: Option<UtcMs>,
    /// The model it runs now: the one that its own thread asked last, whatever its helpers run.
    /// Where nobody can say which that is, all that were asked lately, the latest first.
    pub models: Vec<String>,
    /// Where no request of now tells that model: the one its own thread was last seen on.
    pub last_model: Option<String>,
    /// The model that its own thread asked last, however long ago, where a transcript tells whose
    /// request it was: then it is one of the two above. For who goes by nothing else.
    pub own_model: Option<String>,
    /// Logins it may still use, having begun before the last one changed.
    pub may_still_bill: Vec<String>,
    /// When that one changed. Without any of them it is `account` that the machine has left, and
    /// nobody has said yet for which.
    pub may_still_bill_since: Option<UtcMs>,
    /// The login it used before it was resumed, where nothing tells which it has now.
    pub before: Option<String>,
    /// When the login that the machine had left refused it, which is why it may still use that
    /// one, for a while.
    pub refused: Option<UtcMs>,
}

/// The login of sessions that have none of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultLogin {
    pub account: String,
    pub changed: UtcMs,
}

/// When a session that the login `left` refused at `at` is to try again: twice as long after the
/// change as it was then. Claude Code can go on for a while with the login that it has read, and a
/// session that tried at once would be refused again. One that is on that login for good tries so
/// a handful of times, until that is known of it ([`UNDER_WAY_MS`]).
fn tried_again(left: UtcMs, at: UtcMs) -> UtcMs {
    const AT_LEAST_MS: i64 = 60_000;
    UtcMs(at.0 + (at.0 - left.0).max(AT_LEAST_MS))
}

/// Every limit of every agent and login, for whoever shows them. Of the logins that nobody
/// named that is the one heard last: there is nothing to show the others by.
pub fn limits_now(views: &dyn Views, now: UtcMs) -> StoreResult<Vec<LimitNow>> {
    limits_now_with(views, &views.account_links()?.value, now)
}

/// The same, with what [`Views::account_links`] says. That is all of them, and only a write
/// changes it: whoever asks often keeps it until then.
pub fn limits_now_with(
    views: &dyn Views,
    links: &[AccountLink],
    now: UtcMs,
) -> StoreResult<Vec<LimitNow>> {
    let newest = views.latest_limits(None, now)?.value;
    limits_now_of(views, &newest, links, now)
}

/// The same, from `newest`: what [`Views::latest_limits`] says of everybody at `now`, which
/// whoever keeps the limits keeps too.
pub fn limits_now_of(
    views: &dyn Views,
    newest: &[LimitReading],
    links: &[AccountLink],
    now: UtcMs,
) -> StoreResult<Vec<LimitNow>> {
    let agents: BTreeSet<_> = newest.iter().map(|reading| &reading.provider).collect();
    let mut all = vec![];
    for agent in agents {
        let owners = Owners::new(views, newest, links, &[], agent, now)?;
        let found = windows::read(views, agent, now, &owners)?;
        let no_name = name_of(&Whose::Unnamed(0));
        let is_shown =
            |limit: &LimitNow| limit.reading.account.is_some() || limit.window.account == no_name;
        all.extend(found.into_iter().filter(is_shown));
    }
    Ok(all)
}

impl Asked<'_> {
    /// Every limit of every login. None that is long over: it says nothing about now.
    pub fn limits(&self) -> StoreResult<Limits> {
        let owners = self.owners;
        let found = windows::read(self.views, self.agent, self.now, owners)?;
        let is_unnamed = |limit: &LimitNow| limit.reading.account.is_none();
        let is_nobody_named = found.iter().all(is_unnamed);
        let mut windows: Vec<_> = found.into_iter().map(|limit| limit.window).collect();
        let at_work = self.at_work()?;
        let active = self.active(&windows, is_nobody_named);

        let mut accounts: BTreeSet<&str> = windows.iter().map(|w| &*w.account).collect();
        accounts.extend(active.as_deref());
        let mut logins: Vec<_> = accounts
            .into_iter()
            .map(|account| Login {
                account: account.to_owned(),
                plan: owners.plan_of(account).unwrap_or_default().to_owned(),
                active: active.as_deref() == Some(account),
                sessions: at_work.get(account).copied().unwrap_or_default(),
            })
            .collect();
        logins.sort_by_key(|login| !login.active);
        windows.sort_by_key(|window| logins.iter().position(|l| l.account == window.account));
        Ok(Limits { windows, logins })
    }

    /// The login the machine is on. With one login there is no question which, and of some
    /// without a name it is the one heard last.
    fn active(&self, windows: &[Window], is_nobody_named: bool) -> Option<String> {
        if let Some(login) = self.default_login() {
            return Some(login.account);
        }
        let accounts: BTreeSet<_> = windows.iter().map(|window| &window.account).collect();
        let nobody_since = self.owners.nobody_since(self.here);
        let mut accounts = accounts.into_iter().filter(|account| {
            // Somebody signed in. It can be who is worked with since, and nobody else.
            let is_told = self.switched_to.is_some();
            is_told || nobody_since.is_none_or(|since| self.owners.is_used_since(account, since))
        });
        let found = match self.switched_to {
            Some(to) => accounts.find(|account| same_login(account, to)),
            None if is_nobody_named => accounts.next(), // the empty name is the first
            None => accounts.next().filter(|_| accounts.next().is_none()),
        };
        found.cloned()
    }

    pub fn default_login(&self) -> Option<DefaultLogin> {
        self.owners.default_login(self.here)
    }

    /// The login that an agent finds in `folder`, when that is not the ordinary one.
    pub fn login_of_folder(&self, folder: &str) -> Option<String> {
        self.owners.of_folder(self.here, folder)
    }

    /// `None` when nothing was heard of it yet.
    pub fn session(&self, id: &str) -> StoreResult<Option<Session>> {
        let id = SessionId::new(id);
        let owners = self.owners;
        let told = owners.told_by(&id);
        let mut session = self.models_of(&id, owners.last_heard_of(&id))?;
        let Some((mut account, mut at)) = told else {
            let was_seen = !session.models.is_empty() || session.last_model.is_some();
            return Ok(was_seen.then_some(session));
        };
        if let Some(began) = self.began.filter(|began| at < began.at) {
            match began.login.as_ref().map(account_name) {
                Some(login) if self.has_limits(&login)? => (account, at) = (login, began.at),
                _ => session.before = Some(account.clone()),
            }
        }
        let is_apart = owners.is_apart(&id);
        let left = owners.left(self.here, &account, at);
        // Its request can have been on its way while the login changed: that says nothing of the
        // next one. By when it came alone, as a session that is paused has no other answer.
        let is_late = !self.has_own && left.is_some_and(|left| at.0 <= left.0 + UNDER_WAY_MS);
        let was_here = |changed: UtcMs| {
            let was_unheard = || owners.was_unheard(self.here, at);
            !self.has_own
                && at < changed
                && (owners.was_default(self.here, &account) || was_unheard())
        };
        match owners.default_login(self.here) {
            _ if is_apart => {}
            Some(login) if login.account == account => session.since = Some(login.changed),
            // It worked on the login that was the machine's before, and has had no answer
            // since it changed but such a one. Whether it followed is not known.
            Some(login) if is_late || was_here(login.changed) => {
                session.since = Some(login.changed);
                session.account = Some(login.account);
                let left = left.filter(|_| owners.refused_at(&account, at));
                session.refused = left
                    .filter(|left| self.now < tried_again(*left, at))
                    .and(Some(at));
                if session.refused.is_some() || !owners.all_moved(self.here) {
                    session.may_still_bill_since = Some(login.changed);
                    session.may_still_bill = vec![account];
                }
                return Ok(Some(session));
            }
            Some(_) => {}
            None => {
                let switched = self.switched_to.filter(|to| same_login(&account, to));
                session.since = switched.map(|_| at);
                let nobody = owners.nobody_since(self.here);
                session.may_still_bill_since = nobody.filter(|since| is_late || was_here(*since));
            }
        }
        session.may_still_bill = owners.may_be_on(&id, &account, at).into_iter().collect();
        session.account = Some(account);
        Ok(Some(session))
    }

    /// Whether a limit of `account` is known that can stop anything. Without one a gate has no
    /// reason to, however full they are.
    fn has_limits(&self, account: &str) -> StoreResult<bool> {
        let found = windows::read(self.views, self.agent, self.now, self.owners)?;
        let mut windows = found.iter().map(|limit| &limit.window);
        Ok(windows.any(|window| window.account == account && !window.is_due()))
    }

    /// A session with its models, and nothing else. The model of now is known only if the store
    /// has the session's requests up to now, as far as anyone can tell: they are in the
    /// transcripts, which nobody reads for a question about limits.
    fn models_of(&self, id: &SessionId, heard: Option<UtcMs>) -> StoreResult<Session> {
        /// A limit that does not move is told of a minute late, and a request is stored
        /// when it is done.
        const APART_MS: i64 = 90_000;
        let lately = self.lately();
        let is_now = |last: UtcMs| {
            lately.contains(last.slot()) && last.0 >= heard.unwrap_or(self.now).0 - APART_MS
        };
        let own = match self.marks {
            [] => OwnRequest::Unknown,
            marks => {
                let own = self.views.last_own_request(self.agent, id, self.now, marks);
                own?.value
            }
        };
        let own_model = match &own {
            OwnRequest::Last { model, .. } => Some(model.to_string()),
            OwnRequest::Unknown | OwnRequest::Further => None,
        };
        let mut session = Session {
            own_model,
            ..Session::default()
        };
        if matches!(&own, OwnRequest::Last { at, .. } if is_now(*at)) {
            session.models.extend(session.own_model.clone());
            return Ok(session);
        }
        let names = |used: Vec<(String, UtcMs)>| used.into_iter().map(|(model, _)| model).collect();
        let used = self.asked_in(id, lately)?;
        if used.first().is_some_and(|(_, last)| is_now(*last)) {
            session.models = names(used);
        }
        session.last_model = match own {
            OwnRequest::Unknown if session.models.is_empty() => self.only_one_seen(id)?,
            _ => session.own_model.clone(),
        };
        Ok(session)
    }

    /// The model that a session was last seen on, whoever asked: in the quarter of an hour of its
    /// last request and the one before. Of several nobody knows which its own thread has.
    fn only_one_seen(&self, id: &SessionId) -> StoreResult<Option<String>> {
        let from = Slot(i64::MIN);
        let mut used = self.asked_in(
            id,
            SlotSpan {
                from,
                ..self.lately()
            },
        )?;
        if let Some(from) = used.first().map(|(_, last)| Slot(last.slot().0 - 1)) {
            used.retain(|(_, last)| last.slot() >= from);
        }
        Ok(match &used[..] {
            [(model, _)] => Some(model.clone()),
            _ => None,
        })
    }

    /// The models that a session and its helpers asked in `span` for their work, and when each last,
    /// the latest first.
    fn asked_in(&self, id: &SessionId, span: SlotSpan) -> StoreResult<Vec<(String, UtcMs)>> {
        let used = self.views.usage(&UsageQuery {
            filter: Filter {
                providers: Some([self.agent.clone()].into()),
                sessions: Some([id.clone()].into()),
                ..Filter::default()
            },
            span: Some(span),
            grain: Grain::Whole,
            zone: pacer_domain::Zone::utc(),
            by: vec![Dim::Model, Dim::Project],
            ..UsageQuery::default()
        })?;
        let mut latest: BTreeMap<String, UtcMs> = BTreeMap::new();
        for row in used.value {
            // A request of which nobody knows where it was is the agent's own, as for a title, or
            // one that its transcript does not have yet. Neither says what the session works with.
            // When there is nothing else, as at the very beginning, every limit has to count.
            if let [Some(model), Some(_)] = &row.by[..] {
                let last = latest.entry(model.clone()).or_insert(row.last);
                *last = row.last.max(*last);
            }
        }
        let mut latest: Vec<_> = latest.into_iter().collect();
        latest.sort_by_key(|(_, last)| std::cmp::Reverse(*last));
        Ok(latest)
    }

    /// How many sessions work with each login now: those that asked something lately, and
    /// those that were told of limits, whose requests may not be in the store yet.
    fn at_work(&self) -> StoreResult<BTreeMap<String, usize>> {
        let since = UtcMs(self.now.0 - LATELY_MS);
        let asked = accounts_since(self.views, self.agent, since, self.now)?;
        let asked = asked
            .into_iter()
            .map(|(session, last)| (session, Some(last)));
        let mut sessions: BTreeMap<_, _> = asked.collect();
        let told = self.owners.readings().map(|(reading, _)| reading);
        for session in told.filter_map(|it| it.session.as_ref().filter(|_| it.at >= since)) {
            sessions.entry(session.clone()).or_default();
        }
        let mut at_work = BTreeMap::new();
        for (session, last) in sessions {
            if let Some(account) = self.owners.counted_for(&session, last) {
                *at_work.entry(account).or_default() += 1;
            }
        }
        Ok(at_work)
    }

    /// The quarter of an hour it is and the one before.
    fn lately(&self) -> SlotSpan {
        SlotSpan {
            from: UtcMs(self.now.0 - LATELY_MS).slot(),
            to: Slot(self.now.slot().0 + 1),
        }
    }
}

/// What people and the verdict on file call an account.
fn account_name(account: &AccountId) -> String {
    let inside = account.as_str().strip_prefix(account.realm());
    let name = inside.and_then(|id| id.strip_prefix('/'));
    name.unwrap_or(account.as_str()).to_owned()
}

/// Empty for the login without a name. Another one without was heard before it, and is
/// told apart only by that.
fn name_of(whose: &Whose) -> String {
    match whose {
        Whose::Account(account) => account_name(account),
        Whose::Unnamed(0) => String::new(),
        Whose::Unnamed(nth) => format!("unnamed{}", nth + 1),
    }
}

#[cfg(test)]
mod tests;
