//! A store that keeps the facts and works every answer out from all of them,
//! each time. Too slow for real use and too simple to be wrong in an
//! interesting way, which makes it the answer sheet for the others.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use pacer_domain::{
    AccountId, AccountLinks, Fact, FactKey, FolderObservation, LimitReading, ModelId, ProjectId,
    ProviderId, Record, Request, SessionEventKind, SessionId, SettingChange, SettingScope,
    SourceId, Usage, UtcMs, WindowId, WriterId, settle,
};

use super::lock;
use crate::{
    Answer, Batch, Bucket, ChangeSet, Checkpoint, Cursor, Deriver, Dim, Filter, Grain, Ledger,
    Rederive, Revision, SessionQuery, SessionSummary, Store, StoreError, StoreResult, Topic,
    UsageQuery, UsageRow, Views, WriterRole,
};

#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<State>,
    holder: Mutex<Option<WriterRole>>,
}

#[derive(Clone, Default)]
struct State {
    /// Counts changed records. A record's number is the revision it arrived at.
    changes: u64,
    facts: BTreeMap<FactKey, (u64, Fact)>,
    settings: BTreeMap<FactKey, (u64, SettingChange)>,
    checkpoints: BTreeMap<(SourceId, String), Vec<u8>>,
    rules: Option<u64>,
    counted: Vec<Counted>,
}

/// One request, or one total that covers no known request, ready to be summed.
#[derive(Clone)]
struct Counted {
    at: UtcMs,
    provider: ProviderId,
    account: Option<AccountId>,
    project: Option<ProjectId>,
    model: Option<ModelId>,
    session: Option<SessionId>,
    usage: Usage,
}

impl Store for MemoryStore {
    fn writer(&self, role: WriterRole) -> StoreResult<Box<dyn Ledger + '_>> {
        let mut holder = lock(&self.holder);
        if let Some(other) = *holder {
            return Err(StoreError::Busy(other));
        }
        *holder = Some(role);
        Ok(Box::new(MemoryLedger(self)))
    }
}

struct MemoryLedger<'a>(&'a MemoryStore);

impl Drop for MemoryLedger<'_> {
    fn drop(&mut self) {
        *lock(&self.0.holder) = None;
    }
}

impl Ledger for MemoryLedger<'_> {
    fn apply(&mut self, batch: Batch, derive: &dyn Deriver) -> StoreResult<ChangeSet> {
        batch.facts.iter().try_for_each(Fact::check)?;
        batch.settings.iter().try_for_each(SettingChange::check)?;
        let mut state = lock(&self.0.state);
        if state.rules.is_some_and(|rules| rules != derive.version()) {
            return Err(StoreError::RulesChanged);
        }

        let mut done = ChangeSet::default();
        let mut topics = BTreeSet::new();
        let before = state.changes;
        for fact in batch.facts {
            topics.extend(state.keep_fact(fact, &mut done));
        }
        for change in batch.settings {
            if state.keep_setting(change, &mut done) {
                topics.insert(Topic::Settings);
            }
        }
        for Checkpoint {
            source,
            item,
            state: position,
        } in batch.checkpoints
        {
            match position {
                Some(position) => state.checkpoints.insert((source, item), position),
                None => state.checkpoints.remove(&(source, item)),
            };
        }
        if state.changes != before {
            state.recount(derive);
        }
        done.revision = Revision(state.changes);
        done.topics = topics.into_iter().collect();
        Ok(done)
    }

    fn rederive(&mut self, derive: &dyn Deriver, _requests: usize) -> StoreResult<Rederive> {
        let mut state = lock(&self.0.state);
        if state.rules.is_some_and(|rules| rules != derive.version()) {
            state.recount(derive);
            state.changes += 1; // the answers changed, so the revision must
        }
        Ok(Rederive::Done)
    }

    fn checkpoints(&self, source: &SourceId) -> StoreResult<Vec<Checkpoint>> {
        let state = lock(&self.0.state);
        let mine = state.checkpoints.iter().filter(|((of, _), _)| of == source);
        Ok(mine
            .map(|((source, item), position)| Checkpoint {
                source: source.clone(),
                item: item.clone(),
                state: Some(position.clone()),
            })
            .collect())
    }
}

impl State {
    fn keep_fact(&mut self, fact: Fact, done: &mut ChangeSet) -> &'static [Topic] {
        let key = fact.key();
        let topics = Topic::of(&fact);
        let kept = match self.facts.get(&key) {
            None => {
                done.added += 1;
                fact
            }
            Some((_, old)) => {
                let merged = old.clone().merge(fact);
                if merged == *old {
                    done.unchanged += 1;
                    return &[];
                }
                done.improved += 1;
                merged
            }
        };
        self.changes += 1;
        self.facts.insert(key, (self.changes, kept));
        topics
    }

    fn keep_setting(&mut self, change: SettingChange, done: &mut ChangeSet) -> bool {
        let slot = change.slot();
        let kept = match self.settings.get(&slot) {
            None => {
                done.added += 1;
                change
            }
            Some((_, old)) => {
                let merged = old.clone().merge(change);
                if merged == *old {
                    done.unchanged += 1;
                    return false;
                }
                done.improved += 1;
                merged
            }
        };
        self.changes += 1;
        self.settings.insert(slot, (self.changes, kept));
        true
    }

    fn all(&self) -> impl Iterator<Item = &Fact> {
        self.facts.values().map(|(_, fact)| fact)
    }

    fn recount(&mut self, derive: &dyn Deriver) {
        self.rules = Some(derive.version());

        let links = AccountLinks::new(self.all().filter_map(|fact| match fact {
            Fact::Account(link) => Some(link.clone()),
            _ => None,
        }));
        let mut looks: BTreeMap<(&WriterId, &str), Vec<&FolderObservation>> = BTreeMap::new();
        let mut groups: BTreeMap<FactKey, Vec<Request>> = BTreeMap::new();
        for fact in self.all() {
            match fact {
                Fact::Folder(look) => looks
                    .entry((&look.writer, &look.folder))
                    .or_default()
                    .push(look),
                Fact::Request(request) => groups
                    .entry(request.group())
                    .or_default()
                    .push(request.clone()),
                _ => {}
            }
        }
        for looks in looks.values_mut() {
            looks.sort_by_key(|look| look.at);
        }

        let requests: Vec<_> = groups
            .into_values()
            .flat_map(settle)
            .map(|request| {
                let account = links.account_of(&request).cloned();
                (request, account)
            })
            .collect();
        let mut counted: Vec<_> = requests
            .iter()
            .map(|(request, account)| Counted {
                at: request.at,
                provider: request.provider.clone(),
                account: account.clone(),
                project: request.folder.as_deref().map(|folder| {
                    let looks = looks
                        .get(&(&request.writer, folder))
                        .map_or(&[][..], Vec::as_slice);
                    derive.project(&request.writer, folder, looks)
                }),
                model: request.model.clone(),
                session: request.session.clone(),
                usage: Usage::of_request(request, derive.cost(request)),
            })
            .collect();
        for fact in self.all() {
            let Fact::Total(total) = fact else { continue };
            if requests
                .iter()
                .any(|(request, account)| total.covers(request, account.as_ref()))
            {
                continue;
            }
            counted.push(Counted {
                at: total.counted_at(),
                provider: total.provider.clone(),
                account: total.account.clone(),
                project: None,
                model: total.model.clone(),
                session: total.session.clone(),
                usage: Usage::of_total(total, None),
            });
        }
        self.counted = counted;
    }

    fn matching(
        &self,
        filter: &Filter,
        span: Option<pacer_domain::SlotSpan>,
    ) -> impl Iterator<Item = &Counted> {
        fn fits<T: PartialEq>(wanted: &Option<T>, has: &Option<T>) -> bool {
            wanted.is_none() || wanted == has
        }
        self.counted.iter().filter(move |one| {
            filter
                .provider
                .as_ref()
                .is_none_or(|provider| *provider == one.provider)
                && fits(&filter.account, &one.account)
                && fits(&filter.project, &one.project)
                && fits(&filter.model, &one.model)
                && fits(&filter.session, &one.session)
                && span.is_none_or(|span| span.contains(one.at.slot()))
        })
    }

    fn name_of(&self, provider: &ProviderId, session: &SessionId) -> Option<String> {
        let names = self.all().filter_map(|fact| match fact {
            Fact::Session(event) if event.event == SessionEventKind::Named => Some(event),
            _ => None,
        });
        let latest = names.filter(|event| event.provider == *provider && event.session == *session);
        latest.max_by_key(|event| event.at)?.name.clone()
    }

    fn readings(&self) -> impl Iterator<Item = &LimitReading> {
        self.all().filter_map(|fact| match fact {
            Fact::Limit(reading) => Some(reading),
            _ => None,
        })
    }
}

impl Counted {
    fn name(&self, dim: Dim) -> Option<String> {
        match dim {
            Dim::Provider => Some(self.provider.to_string()),
            Dim::Account => self.account.as_ref().map(ToString::to_string),
            Dim::Project => self.project.as_ref().map(ToString::to_string),
            Dim::Model => self.model.as_ref().map(ToString::to_string),
            Dim::Session => self.session.as_ref().map(ToString::to_string),
        }
    }
}

impl MemoryStore {
    fn answer<T>(&self, work: impl FnOnce(&State) -> T) -> StoreResult<Answer<T>> {
        let state = lock(&self.state);
        Ok(Answer {
            as_of: Revision(state.changes),
            value: work(&state),
        })
    }
}

impl Views for MemoryStore {
    fn revision(&self) -> StoreResult<Revision> {
        Ok(self.answer(|_| ())?.as_of)
    }

    fn usage(&self, query: &UsageQuery) -> StoreResult<Answer<Vec<UsageRow>>> {
        self.answer(|state| {
            let mut sums: BTreeMap<(Bucket, Vec<Option<String>>), Usage> = BTreeMap::new();
            for one in state.matching(&query.filter, query.span) {
                let bucket = match query.grain {
                    Grain::Slot => Bucket::Slot(one.at.slot()),
                    Grain::Day => Bucket::Day(query.zone.day_of(one.at)),
                    Grain::Month => Bucket::Month(query.zone.day_of(one.at).month()),
                    Grain::Whole => Bucket::Whole,
                };
                let by = query.by.iter().map(|dim| one.name(*dim)).collect();
                sums.entry((bucket, by)).or_default().add(&one.usage);
            }
            sums.into_iter()
                .map(|((bucket, by), usage)| UsageRow { bucket, by, usage })
                .collect()
        })
    }

    fn latest_limits(&self, account: Option<&AccountId>) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer(|state| {
            let mut latest: BTreeMap<_, &LimitReading> = BTreeMap::new();
            for reading in state
                .readings()
                .filter(|reading| account.is_none() || reading.account.as_ref() == account)
            {
                let limit = (
                    &reading.account,
                    &reading.window,
                    &reading.source,
                    &reading.provider,
                );
                let held = latest.entry(limit).or_insert(reading);
                // Without an account, two machines may have read at the same moment.
                if (held.at, &held.writer) < (reading.at, &reading.writer) {
                    *held = reading;
                }
            }
            latest.into_values().cloned().collect()
        })
    }

    fn limit_history(
        &self,
        account: &AccountId,
        window: &WindowId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer(|state| {
            let wanted = |reading: &&LimitReading| {
                reading.account.as_ref() == Some(account)
                    && reading.window == *window
                    && reading.at >= since
            };
            let mut history: Vec<_> = state.readings().filter(wanted).cloned().collect();
            history.sort_by(|a, b| {
                (a.at, &a.source, &a.provider).cmp(&(b.at, &b.source, &b.provider))
            });
            history
        })
    }

    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>> {
        self.answer(|state| {
            let mut sessions: BTreeMap<_, SessionSummary> = BTreeMap::new();
            for one in state.matching(&query.filter, query.span) {
                let Some(session) = &one.session else {
                    continue;
                };
                let key = (&one.provider, session);
                let summary = sessions.entry(key).or_insert_with(|| SessionSummary {
                    provider: one.provider.clone(),
                    session: session.clone(),
                    name: state.name_of(&one.provider, session),
                    first: one.at,
                    last: one.at,
                    usage: Usage::default(),
                });
                summary.first = summary.first.min(one.at);
                summary.last = summary.last.max(one.at);
                summary.usage.add(&one.usage);
            }
            let mut sessions: Vec<_> = sessions.into_values().collect();
            sessions.sort_by_cached_key(SessionSummary::place);
            sessions.retain(|summary| {
                query
                    .after
                    .as_ref()
                    .is_none_or(|after| summary.place() > *after)
            });
            sessions.truncate(query.limit);
            sessions
        })
    }

    fn setting(&self, key: &str, scope: &SettingScope) -> StoreResult<Option<SettingChange>> {
        let state = lock(&self.state);
        let mut changes = state.settings.values().map(|(_, change)| change);
        Ok(changes
            .find(|change| change.key == key && change.scope == *scope)
            .cloned())
    }

    fn records_after(&self, cursor: Cursor, limit: usize) -> StoreResult<(Vec<Record>, Cursor)> {
        let state = lock(&self.state);
        let facts = state
            .facts
            .values()
            .map(|(at, fact)| (*at, Record::Fact(fact.clone())));
        let settings = state
            .settings
            .values()
            .map(|(at, change)| (*at, Record::Setting(change.clone())));
        let mut records: Vec<_> = facts
            .chain(settings)
            .filter(|(at, _)| *at > cursor.0)
            .collect();
        records.sort_by_key(|(at, _)| *at);
        records.truncate(limit);
        let next = records.last().map_or(cursor, |(at, _)| Cursor(*at));
        Ok((
            records.into_iter().map(|(_, record)| record).collect(),
            next,
        ))
    }
}
