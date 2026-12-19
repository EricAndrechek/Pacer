//! What is being worked on, and with what.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{AccountId, ModelId, ProjectId, SessionId, SlotSpan, Usage, UtcMs, Zone};
use pacer_ports::{Dim, Filter, Grain, SessionQuery, SessionSummary, Store, StoreResult, UsageQuery};

/// One session, and what its last request was made with and where.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionNow {
    pub session: SessionId,
    pub last: UtcMs,
    /// All it ever used.
    pub usage: Usage,
    /// The one that moved the most tokens.
    pub top_model: Option<ModelId>,
    pub account: Option<AccountId>,
    pub project: Option<ProjectId>,
}

/// The sessions used since `since`, the last one first, at most `most`.
pub fn sessions_now(
    store: &dyn Store,
    since: UtcMs,
    most: usize,
) -> StoreResult<Vec<SessionNow>> {
    let span = SlotSpan {
        from: since.slot(),
        to: pacer_domain::Slot(i64::MAX),
    };
    let found = find(store, Filter::default(), Some(span), most)?.into_iter();
    let found = found.filter(|it| it.last >= since).collect();
    with_details(store, found)
}

/// The session used last, whenever that was.
pub fn last_session(
    store: &dyn Store,
    accounts: Option<BTreeSet<AccountId>>,
) -> StoreResult<Option<SessionNow>> {
    let filter = Filter {
        accounts,
        ..Filter::default()
    };
    let found = find(store, filter, None, 1)?;
    Ok(with_details(store, found)?.pop())
}

pub fn session_now(store: &dyn Store, session: &SessionId) -> StoreResult<Option<SessionNow>> {
    let found = find(store, only(session), None, 1)?;
    Ok(with_details(store, found)?.pop())
}

/// The models `session` used, the last one first, each with when that was.
pub fn models_of(store: &dyn Store, session: &SessionId) -> StoreResult<Vec<(ModelId, UtcMs)>> {
    let mut models = Vec::new();
    for (model, _) in held(store, only(session), Dim::Model)? {
        let model = ModelId::new(model);
        let filter = Filter {
            models: Some([model.clone()].into()),
            ..only(session)
        };
        if let Some(last) = last_use(store, filter)? {
            models.push((model, last));
        }
    }
    models.sort_by_key(|(_, last)| Reverse(*last));
    Ok(models)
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

fn last_use(store: &dyn Store, filter: Filter) -> StoreResult<Option<UtcMs>> {
    let last = find(store, filter, None, 1)?;
    Ok(last.first().map(|session| session.last))
}

/// What there is of `dim`, with what each used.
fn held(store: &dyn Store, filter: Filter, dim: Dim) -> StoreResult<Vec<(String, Usage)>> {
    let rows = store.usage(&UsageQuery {
        filter,
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: vec![dim],
    })?;
    let rows = rows.value.into_iter();
    Ok(rows
        .filter_map(|mut row| Some((row.by.pop()??, row.usage)))
        .collect())
}

/// What one session used, by one thing.
type Parts = BTreeMap<Option<String>, Usage>;

fn with_details(store: &dyn Store, found: Vec<SessionSummary>) -> StoreResult<Vec<SessionNow>> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    // One question for all of them. Most sessions have one account and one project, and
    // need no other.
    let sessions: BTreeSet<_> = found.iter().map(|it| it.session.clone()).collect();
    let rows = store.usage(&UsageQuery {
        filter: Filter {
            sessions: Some(sessions),
            ..Filter::default()
        },
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: vec![Dim::Session, Dim::Account, Dim::Project, Dim::Model],
    })?;
    let mut parts: BTreeMap<String, (Usage, [Parts; 3])> = BTreeMap::new();
    for row in rows.value {
        let mut by = row.by.into_iter();
        let Some(Some(session)) = by.next() else {
            continue;
        };
        let (all, parts) = parts.entry(session).or_default();
        all.add(&row.usage);
        for (parts, id) in parts.iter_mut().zip(by) {
            parts.entry(id).or_default().add(&row.usage);
        }
    }
    let mut sessions = Vec::new();
    for SessionSummary { session, last, .. } in found {
        let (usage, [accounts, projects, models]) =
            parts.remove(session.as_str()).unwrap_or_default();
        let models = models.into_iter();
        let models = models.filter_map(|(model, usage)| Some((usage.tokens.all(), model?)));
        sessions.push(SessionNow {
            account: newest(store, accounts, last, |id| Filter {
                accounts: Some([AccountId::new(id)].into()),
                ..only(&session)
            })?
            .map(AccountId::new),
            project: newest(store, projects, last, |id| Filter {
                projects: Some([ProjectId::new(id)].into()),
                ..only(&session)
            })?
            .map(ProjectId::new),
            top_model: models.max().map(|(_, model)| ModelId::new(model)),
            session,
            last,
            usage,
        });
    }
    Ok(sessions)
}

/// The one of `parts` that the last request, of `last`, belongs to. `None` when that is
/// not known of it.
fn newest(
    store: &dyn Store,
    parts: Parts,
    last: UtcMs,
    filter: impl Fn(&str) -> Filter,
) -> StoreResult<Option<String>> {
    let is_only = parts.len() == 1;
    for id in parts.into_keys().flatten() {
        if is_only || last_use(store, filter(&id))? == Some(last) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let last = last_session(&machine.store, None).unwrap().unwrap();
        assert_eq!(last, found[0]);
        let one = session_now(&machine.store, &SessionId::new("s3")).unwrap();
        assert_eq!(one.unwrap().last, UtcMs(NOON - 50 * HOUR));
        let none = session_now(&machine.store, &SessionId::new("s4")).unwrap();
        assert_eq!(none, None);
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
