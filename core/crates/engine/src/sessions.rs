//! What is being worked on, and with what.
//!
//! An agent also makes small requests of its own, such as for a title, and often of another
//! model. Only telemetry tells of those, and it does not know where they were made. So what
//! was used where nobody knows says nothing of a session's work, unless it is all there is.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{
    AccountId, ModelId, ProjectId, ProviderId, SessionId, Slot, SlotSpan, Usage, UtcMs,
};
use pacer_ports::{
    Dim, Filter, SessionQuery, SessionSummary, Store, StoreResult, UsageQuery, UsageRow, Views,
};

const LATELY_MS: i64 = 24 * 60 * 60 * 1000;

/// One session, and what its last request was made with and where.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionNow {
    pub session: SessionId,
    /// What a person calls it.
    pub name: Option<String>,
    /// The version of the agent that it ended with, if that says it.
    pub client: Option<String>,
    pub first: UtcMs,
    pub last: UtcMs,
    /// All it ever used.
    pub usage: Usage,
    /// The one that moved the most tokens.
    pub top_model: Option<ModelId>,
    pub account: Option<AccountId>,
    pub project: Option<ProjectId>,
}

impl SessionNow {
    pub fn used(&self) -> SessionUsed {
        SessionUsed {
            session: self.session.clone(),
            last: self.last,
            account: self.account.clone(),
        }
    }
}

/// The sessions used since `since`, the last one first, at most `most`.
pub fn sessions_now(store: &dyn Store, since: UtcMs, most: usize) -> StoreResult<Vec<SessionNow>> {
    let span = SlotSpan {
        from: since.slot(),
        to: Slot(i64::MAX),
    };
    let found = find(store, Filter::default(), Some(span), most)?.into_iter();
    let found = found.filter(|it| it.last >= since).collect();
    with_details(store, found)
}

/// When a session was used last, and what account that is counted for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUsed {
    pub session: SessionId,
    pub last: UtcMs,
    pub account: Option<AccountId>,
}

/// Every session used since `since`, by its name, with what [`sessions_now`] says of these: from
/// the sums of that time alone, where all that the others need is read of everything that each
/// session ever did. A session goes on for weeks, and which accounts are in use is asked after
/// every few requests of any.
pub fn sessions_used(views: &dyn Views, since: UtcMs) -> StoreResult<Vec<SessionUsed>> {
    let span = SlotSpan {
        from: since.slot(),
        to: Slot(i64::MAX),
    };
    let used = last_of_each(views, Filter::default(), span, since)?;
    let used = used.map(|(session, last, account)| SessionUsed {
        session,
        last,
        account,
    });
    Ok(used.collect())
}

/// Of every session that something was used in since `since`, when it was last and whose that
/// is, from the sums of `span`.
fn last_of_each(
    views: &dyn Views,
    filter: Filter,
    span: SlotSpan,
    since: UtcMs,
) -> StoreResult<impl Iterator<Item = (SessionId, UtcMs, Option<AccountId>)>> {
    let used = views.usage(&UsageQuery {
        filter,
        span: Some(span),
        by: vec![Dim::Session, Dim::Account],
        ..UsageQuery::default()
    })?;
    let mut sessions: BTreeMap<String, Last<Option<String>>> = BTreeMap::new();
    for row in used.value.into_iter().filter(|row| row.last >= since) {
        if let Ok([Some(session), account]) = <[_; 2]>::try_from(row.by) {
            sessions.entry(session).or_default().see(row.last, account);
        }
    }
    Ok(sessions.into_iter().filter_map(|(session, last)| {
        let (at, account) = last.0?;
        Some((SessionId::new(session), at, account.map(AccountId::new)))
    }))
}

/// The session used last, whenever that was.
pub fn last_session(
    store: &dyn Store,
    accounts: Option<BTreeSet<AccountId>>,
    now: UtcMs,
) -> StoreResult<Option<SessionNow>> {
    let filter = Filter {
        accounts,
        ..Filter::default()
    };
    // It is nearly always of today, and looking through years takes that much longer.
    let lately = SlotSpan {
        from: UtcMs(now.0 - LATELY_MS).slot(),
        to: Slot(i64::MAX),
    };
    let mut found = find(store, filter.clone(), Some(lately), 1)?;
    if found.is_empty() {
        found = find(store, filter, None, 1)?;
    }
    Ok(with_details(store, found)?.pop())
}

pub fn session_now(store: &dyn Store, session: &SessionId) -> StoreResult<Option<SessionNow>> {
    let found = find(store, only(session), None, 1)?;
    Ok(with_details(store, found)?.pop())
}

/// The folder of the first request of `session` that says where it was made, as `agent` wrote
/// it: where it began, whatever folder a command of its went to later. `None` for one that
/// nothing is known of yet.
pub fn began_in(
    views: &dyn Views,
    agent: &ProviderId,
    session: &SessionId,
) -> StoreResult<Option<String>> {
    let query = UsageQuery {
        filter: Filter {
            providers: Some([agent.clone()].into()),
            ..only(session)
        },
        by: vec![Dim::Folder],
        ..UsageQuery::default()
    };
    let rows = views.usage(&query)?.value.into_iter();
    let folders = rows.filter_map(|row| Some((row.first, row.by.into_iter().next()??)));
    Ok(folders.min().map(|(_, folder)| folder))
}

/// Every session that used something `filter` lets through in `span`, the last one first.
/// What is told of each is of all it ever did.
pub fn sessions_in(
    store: &dyn Store,
    filter: Filter,
    span: Option<SlotSpan>,
) -> StoreResult<Vec<SessionNow>> {
    let found = find(store, filter, span, usize::MAX)?;
    with_details(store, found)
}

/// The models `session` works with, the last one first, each with when that was.
pub fn models_of(store: &dyn Store, session: &SessionId) -> StoreResult<Vec<(ModelId, UtcMs)>> {
    let mut rows = whole(store, only(session), &[Dim::Model, Dim::Project])?;
    let is_at_work = |row: &UsageRow| row.by[1].is_some();
    if rows.iter().any(is_at_work) {
        rows.retain(is_at_work);
    }
    let mut last_of: BTreeMap<String, UtcMs> = BTreeMap::new();
    for mut row in rows {
        if let Some(model) = row.by.swap_remove(0) {
            let last = last_of.entry(model).or_insert(row.last);
            *last = row.last.max(*last);
        }
    }
    let models = last_of.into_iter();
    let mut models: Vec<_> = models.map(|(id, at)| (ModelId::new(id), at)).collect();
    models.sort_by_key(|(_, last)| Reverse(*last));
    Ok(models)
}

/// Every session of `agent` that asked something since `since`, with when it did last and the
/// account that this is counted for: the one that has it in the use by account.
pub(crate) fn accounts_since(
    views: &dyn Views,
    agent: &ProviderId,
    since: UtcMs,
    now: UtcMs,
) -> StoreResult<BTreeMap<SessionId, (UtcMs, Option<AccountId>)>> {
    let filter = Filter {
        providers: Some([agent.clone()].into()),
        ..Filter::default()
    };
    let span = SlotSpan {
        from: since.slot(),
        to: Slot(now.slot().0 + 1),
    };
    let used = last_of_each(views, filter, span, since)?;
    let used = used.map(|(session, last, account)| (session, (last, account)));
    Ok(used.collect())
}

fn only(session: &SessionId) -> Filter {
    Filter {
        sessions: Some([session.clone()].into()),
        ..Filter::default()
    }
}

fn find(
    store: &dyn Store,
    filter: Filter,
    span: Option<SlotSpan>,
    limit: usize,
) -> StoreResult<Vec<SessionSummary>> {
    let query = SessionQuery {
        filter,
        span,
        limit,
        after: None,
    };
    Ok(store.sessions(&query)?.value)
}

/// All there ever was, by `by`.
fn whole(store: &dyn Store, filter: Filter, by: &[Dim]) -> StoreResult<Vec<UsageRow>> {
    let rows = store.usage(&UsageQuery {
        filter,
        by: by.to_vec(),
        ..UsageQuery::default()
    })?;
    Ok(rows.value)
}

/// What was so last, and when, of rows that come in any order.
struct Last<T>(Option<(UtcMs, T)>);

impl<T> Default for Last<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Last<T> {
    fn see(&mut self, at: UtcMs, it: T) {
        if self.0.as_ref().is_none_or(|(last, _)| *last < at) {
            self.0 = Some((at, it));
        }
    }
}

/// What one session did, as its rows come in.
#[derive(Default)]
struct Did {
    usage: Usage,
    first: Option<UtcMs>,
    models: BTreeMap<String, u64>,
    account: Last<Option<String>>,
    /// Where it was when that was last known.
    project: Last<String>,
}

impl Did {
    /// `by` is the model, the account and the project.
    fn add(&mut self, row: &UsageRow, by: [Option<String>; 3]) {
        let [model, account, project] = by;
        self.usage.add(&row.usage);
        self.first = self.first.into_iter().chain([row.first]).min();
        if let Some(model) = model {
            *self.models.entry(model).or_default() += row.usage.tokens.all();
        }
        self.account.see(row.last, account);
        if let Some(project) = project {
            self.project.see(row.last, project);
        }
    }
}

fn with_details(store: &dyn Store, found: Vec<SessionSummary>) -> StoreResult<Vec<SessionNow>> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let sessions = found.iter().map(|it| it.session.clone()).collect();
    let filter = Filter {
        sessions: Some(sessions),
        ..Filter::default()
    };
    let by = [Dim::Session, Dim::Model, Dim::Account, Dim::Project];
    let mut sessions: BTreeMap<String, Did> = BTreeMap::new();
    for mut row in whole(store, filter, &by)? {
        let by = std::mem::take(&mut row.by);
        if let Ok([Some(session), model, account, project]) = <[_; 4]>::try_from(by) {
            let did = sessions.entry(session).or_default();
            did.add(&row, [model, account, project]);
        }
    }
    let found = found.into_iter().map(|summary| {
        let did = sessions
            .remove(summary.session.as_str())
            .unwrap_or_default();
        let models = did.models.into_iter().map(|(id, tokens)| (tokens, id));
        let account = did.account.0.and_then(|(_, account)| account);
        SessionNow {
            session: summary.session,
            name: summary.name,
            client: summary.client,
            // The summary knows no more than it was asked about.
            first: did.first.unwrap_or(summary.first),
            last: summary.last,
            usage: did.usage,
            top_model: models.max().map(|(_, id)| ModelId::new(id)),
            account: account.map(AccountId::new),
            project: did.project.0.map(|(_, project)| ProjectId::new(project)),
        }
    });
    Ok(found.collect())
}

#[cfg(test)]
mod tests {
    use pacer_domain::{AccountLink, Evidence, Extras, Request, SourceId};
    use pacer_ports::Batch;

    use super::*;
    use crate::Work;
    use crate::testing::{HOUR, Machine, NOON, request};

    /// `(id, hour, session, model, folder, input)`
    fn machine(requests: &[(&str, i64, &str, &str, &str, u64)]) -> Machine {
        let mut machine = Machine::new();
        let requests: Vec<_> = requests
            .iter()
            .map(|(id, hour, session, model, folder, input)| {
                let mut one = request(id, NOON - hour * HOUR, model, folder);
                one.session = Some(SessionId::new(*session));
                one.tokens.input = Some(*input);
                one
            })
            .collect();
        machine.agent_did(&[&requests]);
        machine.disk.put("/w/acme", None);
        machine.disk.put("/w/globex", None);
        machine.catch_up();
        machine
    }

    #[test]
    fn each_with_where_it_was_last_and_the_model_it_used_most() {
        let machine = machine(&[
            ("a1", 5, "s1", "large", "/w/acme", 1000),
            ("a2", 1, "s1", "small", "/w/globex", 10),
            ("b1", 2, "s2", "small", "/w/acme", 10),
            ("c1", 50, "s3", "small", "/w/acme", 10),
        ]);
        let found = sessions_now(&machine.store, UtcMs(NOON - 3 * HOUR), 10).unwrap();
        let told: Vec<_> = found
            .iter()
            .map(|it| {
                let project = it.project.as_ref().unwrap().as_str();
                let project = project.rsplit('/').next().unwrap();
                let model = it.top_model.as_ref().unwrap().as_str();
                (it.session.as_str(), project, model, it.usage.requests)
            })
            .collect();
        assert_eq!(
            told,
            [("s1", "globex", "large", 2), ("s2", "acme", "small", 1)]
        );
        assert_eq!(found[0].last, UtcMs(NOON - HOUR));
        let last = last_session(&machine.store, None, UtcMs(NOON))
            .unwrap()
            .unwrap();
        assert_eq!(last, found[0]);
        let much_later = UtcMs(NOON + 1000 * HOUR);
        let last = last_session(&machine.store, None, much_later).unwrap();
        assert_eq!(last.as_ref(), Some(&found[0]));
        let one = session_now(&machine.store, &SessionId::new("s3")).unwrap();
        assert_eq!(one.unwrap().last, UtcMs(NOON - 50 * HOUR));
        let none = session_now(&machine.store, &SessionId::new("s4")).unwrap();
        assert_eq!(none, None);
    }

    /// Whose a session is now, and not whose it was: of those used since, whenever they began.
    #[test]
    fn who_was_used_is_what_all_of_a_session_says() {
        let hours = [
            ("a1", 50, "s1"),
            ("a2", 2, "s1"),
            ("b1", 30, "s2"),
            ("c1", 3, "s3"),
            ("c2", 1, "s3"),
            ("d1", 1, "s4"),
        ];
        let requests = hours.map(|(id, hour, session)| (id, hour, session, "m", "/w/acme", 1));
        let mut machine = machine(&requests);
        let link = |session: &str, account: &str, hour: i64| AccountLink {
            provider: machine.agents[0].id.clone(),
            writer: machine.store.id().clone(),
            at: UtcMs(NOON - hour * HOUR),
            account: Some(AccountId::new(account)),
            session: Some(SessionId::new(session)),
            login: None,
            evidence: Evidence::Response,
            plan: None,
            name: None,
            extras: Extras::default(),
        };
        let links = [
            link("s1", "acme", 60),
            link("s1", "globex", 3),
            link("s2", "acme", 60),
            link("s3", "globex", 60),
            link("s3", "acme", 2),
        ];
        let pushed = Batch {
            facts: links.map(Into::into).into(),
            ..Batch::default()
        };
        machine.agents.clear();
        let work = Work {
            pushed: &[pushed],
            ..machine.work()
        };
        machine.engine().catch_up(&work, &mut |_| {});
        for hours in [0, 1, 2, 3, 40, 100] {
            for since in [NOON - hours * HOUR, NOON - hours * HOUR + 1] {
                let all = sessions_now(&machine.store, UtcMs(since), 10_000).unwrap();
                let mut all: Vec<_> = all.iter().map(SessionNow::used).collect();
                all.sort_by(|a, b| a.session.cmp(&b.session));
                let used = sessions_used(&machine.store, UtcMs(since)).unwrap();
                assert_eq!(used, all, "since {hours} h");
            }
        }
        let used = sessions_used(&machine.store, UtcMs(NOON - 2 * HOUR)).unwrap();
        let used = used.iter().map(|it| {
            let account = it.account.as_ref().map(AccountId::as_str);
            (it.session.as_str(), account)
        });
        let now = [("s1", Some("globex")), ("s3", Some("acme")), ("s4", None)];
        assert_eq!(used.collect::<Vec<_>>(), now);
    }

    #[test]
    fn what_an_agent_asks_for_itself_moves_no_session() {
        let mut machine = machine(&[
            ("a1", 5, "s1", "small", "/w/globex", 1),
            ("a2", 2, "s1", "large", "/w/acme", 1),
        ]);
        let session = SessionId::new("s1");
        let before = models_of(&machine.store, &session).unwrap();
        // As telemetry tells of a title, and of a session without a transcript.
        let own = |id: &str, session: &str| Request {
            session: Some(SessionId::new(session)),
            folder: None,
            source: SourceId::new("telemetry"),
            ..request(id, NOON, "small", "")
        };
        let writer = machine.store.id().clone();
        let pushed = ["s1", "s2"].map(|of| {
            let mut own = own(&format!("own-{of}"), of);
            own.writer = writer.clone();
            own.into()
        });
        machine.agents.clear();
        let pushed = Batch {
            facts: pushed.into(),
            ..Batch::default()
        };
        let work = Work {
            pushed: &[pushed],
            ..machine.work()
        };
        machine.engine().catch_up(&work, &mut |_| {});

        let now = session_now(&machine.store, &session).unwrap().unwrap();
        assert_eq!((now.last, now.usage.requests), (UtcMs(NOON), 3));
        assert!(now.project.unwrap().as_str().ends_with("/w/acme"));
        assert_eq!(models_of(&machine.store, &session).unwrap(), before);
        assert_eq!(before[0].0.as_str(), "large");

        let only = SessionId::new("s2");
        let now = session_now(&machine.store, &only).unwrap().unwrap();
        assert_eq!(now.project, None);
        let models = models_of(&machine.store, &only).unwrap();
        assert_eq!(models, [(ModelId::new("small"), UtcMs(NOON))]);
    }

    /// Where its first request was made, however many it made elsewhere since. What an agent asks
    /// for itself, before that, says no folder.
    #[test]
    fn a_session_began_where_its_first_request_was_made() {
        let mut requests = vec![("a1", 5, "s1", "small", "/w/acme", 1)];
        requests.extend([
            ("a2", 4, "s1", "small", "/w/globex", 900),
            ("a3", 3, "s1", "large", "/w/globex", 900),
            ("b1", 9, "s2", "large", "/w/globex", 1),
        ]);
        let machine = machine(&requests);
        let agent = machine.agents[0].id.clone();
        let of =
            |session: &str| began_in(&machine.store, &agent, &SessionId::new(session)).unwrap();
        assert_eq!(of("s1").as_deref(), Some("/w/acme"));
        assert_eq!(of("s2").as_deref(), Some("/w/globex"));
        assert_eq!(of("s3"), None);
        let other = ProviderId::new("agent-b");
        let of_another = began_in(&machine.store, &other, &SessionId::new("s1"));
        assert_eq!(of_another.unwrap(), None);
    }

    #[test]
    fn models_by_when_they_were_used_last() {
        let machine = machine(&[
            ("a1", 5, "s1", "large", "/w/acme", 1),
            ("a2", 4, "s1", "small", "/w/acme", 1),
            ("a3", 3, "s1", "large", "/w/acme", 1),
            ("b1", 1, "s2", "other", "/w/acme", 1),
        ]);
        let models = models_of(&machine.store, &SessionId::new("s1")).unwrap();
        let at = |hour: i64| UtcMs(NOON - hour * HOUR);
        assert_eq!(
            models,
            [
                (ModelId::new("large"), at(3)),
                (ModelId::new("small"), at(4))
            ]
        );
    }
}
