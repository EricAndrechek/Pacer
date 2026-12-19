//! What is being worked on, and with what.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{AccountId, ModelId, ProjectId, SessionId, Slot, SlotSpan, Usage, UtcMs, Zone};
use pacer_ports::{
    Dim, Filter, Grain, SessionQuery, SessionSummary, Store, StoreResult, UsageQuery,
};

const LATELY_MS: i64 = 24 * 60 * 60 * 1000;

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
pub fn sessions_now(store: &dyn Store, since: UtcMs, most: usize) -> StoreResult<Vec<SessionNow>> {
    let span = SlotSpan {
        from: since.slot(),
        to: Slot(i64::MAX),
    };
    let found = find(store, Filter::default(), Some(span), most)?.into_iter();
    let found = found.filter(|it| it.last >= since).collect();
    with_details(store, found)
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

fn with_details(store: &dyn Store, found: Vec<SessionSummary>) -> StoreResult<Vec<SessionNow>> {
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let sessions = found.iter().map(|it| it.session.clone()).collect();
    let rows = store.usage(&UsageQuery {
        filter: Filter {
            sessions: Some(sessions),
            ..Filter::default()
        },
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: vec![Dim::Session, Dim::Model],
    })?;
    let mut used: BTreeMap<String, (Usage, Vec<(u64, String)>)> = BTreeMap::new();
    for mut row in rows.value {
        let (model, session) = (row.by.pop().flatten(), row.by.pop().flatten());
        let Some(session) = session else {
            continue;
        };
        let (all, models) = used.entry(session).or_default();
        all.add(&row.usage);
        models.extend(model.map(|model| (row.usage.tokens.all(), model)));
    }
    let mut sessions = Vec::new();
    for SessionSummary { session, last, .. } in found {
        let (usage, models) = used.remove(session.as_str()).unwrap_or_default();
        sessions.push(SessionNow {
            account: of_last(store, &session, last, Dim::Account)?.map(AccountId::new),
            project: of_last(store, &session, last, Dim::Project)?.map(ProjectId::new),
            top_model: models.into_iter().max().map(|(_, id)| ModelId::new(id)),
            session,
            last,
            usage,
        });
    }
    Ok(sessions)
}

/// Whose, or where, the last request of `session` was, at `last`. `None` when that is
/// not known of it.
fn of_last(
    store: &dyn Store,
    session: &SessionId,
    last: UtcMs,
    dim: Dim,
) -> StoreResult<Option<String>> {
    // Most sessions have one of each. Of the others, what they did just then is enough
    // to look through.
    let slot = SlotSpan {
        from: last.slot(),
        to: Slot(last.slot().0 + 1),
    };
    let rows = store.usage(&UsageQuery {
        filter: only(session),
        span: Some(slot),
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: vec![dim],
    })?;
    let mut ids: Vec<_> = rows
        .value
        .into_iter()
        .filter_map(|mut row| row.by.pop())
        .collect();
    if ids.len() == 1 {
        return Ok(ids.pop().flatten());
    }
    for id in ids.into_iter().flatten() {
        let mut filter = only(session);
        match dim {
            Dim::Account => filter.accounts = Some([AccountId::new(&id)].into()),
            _ => filter.projects = Some([ProjectId::new(&id)].into()),
        }
        let found = find(store, filter, Some(slot), 1)?;
        if found.first().is_some_and(|it| it.last == last) {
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
