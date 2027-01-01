//! A store that keeps the facts and works every answer out from all of them,
//! each time. Too slow for real use and too simple to be wrong in an
//! interesting way, which makes it the answer sheet for the others.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use pacer_domain::{
    AccountId, AccountLink, AccountLinks, Fact, FactKey, FolderObservation, FolderState, FromLater,
    LIMIT_BUCKET_MS, LimitId, LimitModel, LimitReading, MachineObservation, ModelId, ProjectId,
    ProviderError, ProviderId, Record, Request, SessionEventKind, SessionId, SettingChange,
    SettingScope, Slot, SourceId, StoreFile, TRANSCRIPT, Usage, UtcMs, WriterId, nobody_after,
    put_back, settle, settle_errors, settle_limits,
};

use super::lock;
use crate::{
    Answer, Batch, Bucket, ChangeSet, Checkpoint, CountedPage, CountedRequest, Cursor, Deriver,
    Dim, EndedLimit, Filter, FolderLooks, Gap, Gaps, Grain, Ledger, MOST_OF_HELPERS, Mark, Missed,
    OwnRequest, Readings, Rederive, Revision, SessionQuery, SessionSummary, Store, StoreError,
    StoreResult, Topic, UsageQuery, UsageRow, Views, WriterRole,
};

pub struct MemoryStore {
    id: WriterId,
    /// The file it is as if it were in: none, as it is in none.
    file: Option<StoreFile>,
    state: Mutex<State>,
    holder: Mutex<Option<WriterRole>>,
    /// Takes nothing, as with a full disk.
    pub is_full: AtomicBool,
    /// How many requests each batch had that it took, of those that had any.
    pub taken: Arc<Mutex<Vec<usize>>>,
}

impl Default for MemoryStore {
    fn default() -> Self {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        Self::with_id(WriterId::new(format!("memory-{made}")))
    }
}

impl MemoryStore {
    /// One that has the id of another store, to compare the two.
    pub fn with_id(id: WriterId) -> Self {
        Self {
            id,
            file: None,
            state: Mutex::default(),
            holder: Mutex::default(),
            is_full: AtomicBool::new(false),
            taken: Arc::default(),
        }
    }

    /// As if it were in a file, as a copy of another store is in another one with the same id.
    pub fn in_file(mut self, file: StoreFile) -> Self {
        self.file = Some(file);
        self
    }
}

#[derive(Clone, Default)]
struct State {
    /// Counts changed records. A record's number is the revision it arrived at.
    changes: u64,
    facts: BTreeMap<FactKey, (u64, Fact)>,
    settings: BTreeMap<FactKey, (u64, SettingChange)>,
    checkpoints: BTreeMap<(SourceId, String), Vec<u8>>,
    gaps: BTreeMap<(SourceId, String), Gaps>,
    /// The rules `counted` follows.
    prices: BTreeMap<(ProviderId, ModelId), u64>,
    projects: Option<u64>,
    /// How many requests [`Ledger::rederive`] has been allowed since it last finished.
    redone: usize,
    counted: Vec<Counted>,
    /// When facts count from that have another date themselves.
    put_back: BTreeMap<FactKey, UtcMs>,
    limit_models: BTreeSet<LimitModel>,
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
    folder: Option<String>,
    /// The agent's version, if the request says it. A total is no request.
    client: Option<Option<String>>,
    usage: Usage,
    /// As it is counted. A total is none.
    request: Option<Request>,
}

impl Store for MemoryStore {
    fn id(&self) -> &WriterId {
        &self.id
    }

    fn file(&self) -> Option<StoreFile> {
        self.file.clone()
    }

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
        if self.0.is_full.load(Ordering::Relaxed) {
            return Err(StoreError::Full);
        }
        batch.facts.iter().try_for_each(Fact::check)?;
        batch.settings.iter().try_for_each(SettingChange::check)?;
        let mut state = lock(&self.0.state);
        if !state.follows(derive) {
            return Err(StoreError::RulesChanged);
        }

        let facts = batch.facts.iter();
        let requests = facts.filter(|fact| matches!(fact, Fact::Request(_)));
        let requests = requests.count();
        if requests > 0 {
            lock(&self.0.taken).push(requests);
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
        for gaps in batch.gaps {
            if state.keep_gaps(gaps) {
                topics.insert(Topic::Gaps);
            }
        }
        if state.changes != before {
            state.recount(derive);
        }
        done.revision = Revision(state.changes);
        done.topics = topics.into_iter().collect();
        Ok(done)
    }

    fn clock_says(&mut self, now: UtcMs, derive: &dyn Deriver) -> StoreResult<ChangeSet> {
        let mut state = lock(&self.0.state);
        if !state.follows(derive) {
            return Err(StoreError::RulesChanged);
        }
        let mine = |fact: &Fact| match fact {
            Fact::Limit(reading) => reading.writers().eq([&self.0.id]),
            Fact::Account(link) => link.writer == self.0.id,
            _ => false,
        };
        let (mut later, mut before) = (vec![], None);
        for (key, (_, fact)) in state.facts.iter().filter(|(_, (_, fact))| mine(fact)) {
            let at = state.counts_from(key, fact);
            if at <= now {
                before = before.max(Some(at));
                continue;
            }
            let begun = match fact {
                Fact::Limit(reading) => reading.begun(),
                _ => None,
            };
            let key = key.clone();
            later.push(FromLater { key, at, begun });
        }
        let mut done = ChangeSet::default();
        let mut topics = BTreeSet::new();
        let (mut links, mut last) = (vec![], UtcMs(i64::MIN));
        for (key, at) in put_back(later, before, now) {
            let fact = &state.facts[&key].1;
            topics.extend(Topic::of(fact));
            if let Fact::Account(link) = fact {
                links.push(AccountLink { at, ..link.clone() });
            }
            last = last.max(at);
            state.put_back.insert(key, at);
        }
        for link in nobody_after(&links, last) {
            topics.extend(state.keep_fact(link.into(), &mut done));
        }
        if !topics.is_empty() {
            state.changes += 1;
            state.recount(derive);
        }
        // A link that counts from another moment now: nothing says what that moved.
        if topics.contains(&Topic::Accounts) {
            done.reach.moved(UtcMs(i64::MIN));
            done.reach.reread(UtcMs(i64::MIN));
        }
        done.revision = Revision(state.changes);
        done.topics = topics.into_iter().collect();
        Ok(done)
    }

    /// Counting anew is one step here. What is done in several is the waiting, so
    /// that whoever is tested against this store goes through it too.
    fn rederive(&mut self, derive: &dyn Deriver, requests: usize) -> StoreResult<Rederive> {
        let mut state = lock(&self.0.state);
        if !state.follows(derive) {
            state.redone = state.redone.saturating_add(requests.max(1));
            if state.redone < state.to_redo(derive) {
                return Ok(Rederive::More);
            }
            state.recount(derive);
            state.changes += 1; // the answers changed, so the revision must
        }
        state.redone = 0;
        Ok(Rederive::Done)
    }

    fn checkpoints(
        &self,
        source: &SourceId,
        changed: Option<&[PathBuf]>,
    ) -> StoreResult<Vec<Checkpoint>> {
        let state = lock(&self.0.state);
        let wanted = |item: &str| {
            changed.is_none_or(|paths| paths.iter().any(|path| Path::new(item).starts_with(path)))
        };
        let all = state.checkpoints.iter();
        let mine = all.filter(|((of, item), _)| of == source && wanted(item));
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
        let model = match &fact {
            Fact::Limit(reading) => reading.model_of_number(),
            _ => None,
        };
        let is_news = model.is_some_and(|model| self.limit_models.insert(model));
        let kept = match self.facts.get(&key) {
            None => {
                done.added += 1;
                fact
            }
            Some((_, old)) => {
                let merged = old.clone().merge(fact);
                if merged == *old {
                    done.unchanged += 1;
                    self.changes += u64::from(is_news);
                    return if is_news { topics } else { &[] };
                }
                done.improved += 1;
                if merged.at() != old.at() {
                    self.put_back.remove(&key); // it is another one's date now
                }
                if matches!(merged, Fact::Request(_)) {
                    done.reach.stored(old.at());
                }
                merged
            }
        };
        match &kept {
            // With every copy of it that there is: which is counted, and when, can be another.
            Fact::Request(request) => {
                done.reach.stored(request.at);
                let is_copy = |copy: &Request| {
                    copy.id.request() == request.id.request()
                        && copy.id.stand_in() == request.id.stand_in()
                        && copy.provider == request.provider
                };
                let copies = self.facts.values().filter_map(|(_, fact)| match fact {
                    Fact::Request(copy) if is_copy(copy) => Some(copy.at),
                    _ => None,
                });
                copies.for_each(|at| done.reach.stored(at));
            }
            // All is counted anew here, and nothing says what a link moved.
            Fact::Account(_) => {
                done.reach.moved(UtcMs(i64::MIN));
                done.reach.reread(UtcMs(i64::MIN));
            }
            _ => {}
        }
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

    fn keep_gaps(&mut self, mut gaps: Gaps) -> bool {
        gaps.gaps.sort();
        let key = (gaps.source.clone(), gaps.item.clone());
        let is_new = match gaps.gaps.is_empty() {
            true => self.gaps.remove(&key).is_some(),
            false => self.gaps.insert(key, gaps.clone()) != Some(gaps),
        };
        self.changes += u64::from(is_new);
        is_new
    }

    fn all(&self) -> impl Iterator<Item = &Fact> {
        self.facts.values().map(|(_, fact)| fact)
    }

    fn counts_from(&self, key: &FactKey, fact: &Fact) -> UtcMs {
        self.put_back.get(key).copied().unwrap_or(fact.at())
    }

    /// By the dates they count from.
    fn links(&self) -> impl Iterator<Item = AccountLink> {
        self.facts.iter().filter_map(|(key, (_, fact))| match fact {
            Fact::Account(link) => Some(AccountLink {
                at: self.counts_from(key, fact),
                ..link.clone()
            }),
            _ => None,
        })
    }

    fn requests(&self) -> impl Iterator<Item = &Request> {
        self.all().filter_map(|fact| match fact {
            Fact::Request(request) => Some(request),
            _ => None,
        })
    }

    /// Whether `counted` is what `derive` would make of the facts.
    fn follows(&self, derive: &dyn Deriver) -> bool {
        let same = |((provider, model), version): (&(ProviderId, ModelId), &u64)| {
            *version == derive.cost_version(provider, model)
        };
        self.projects
            .is_none_or(|version| version == derive.project_version())
            && self.prices.iter().all(same)
    }

    /// How many requests the rules of `derive` can change something for.
    fn to_redo(&self, derive: &dyn Deriver) -> usize {
        let moved = self.projects != Some(derive.project_version());
        let repriced = |request: &Request| {
            let Some(model) = request.model.clone() else {
                return false;
            };
            let version = derive.cost_version(&request.provider, &model);
            self.prices.get(&(request.provider.clone(), model)) != Some(&version)
        };
        self.requests()
            .filter(|request| (moved && request.folder.is_some()) || repriced(request))
            .count()
    }

    fn recount(&mut self, derive: &dyn Deriver) {
        self.projects = Some(derive.project_version());
        self.prices = self
            .requests()
            .filter_map(|request| Some((request.provider.clone(), request.model.clone()?)))
            .map(|of| {
                let version = derive.cost_version(&of.0, &of.1);
                (of, version)
            })
            .collect();

        let links = AccountLinks::new(self.links());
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
                project: request.folder.as_deref().and_then(|folder| {
                    let of = |writer| looks.get(&(writer, folder)).map_or(&[][..], Vec::as_slice);
                    let found = |look: &&FolderObservation| look.state != FolderState::Gone;
                    let writer = request
                        .writers()
                        .find(|writer| of(writer).iter().any(found))
                        .unwrap_or(&request.writer);
                    let mut projects = derive.projects(writer, folder, of(writer));
                    projects.retain(|(from, _)| *from <= request.at);
                    projects.pop().map(|(_, project)| project)
                }),
                model: request.model.clone(),
                session: request.session.clone(),
                folder: request.folder.clone(),
                client: Some(request.client.clone()),
                usage: Usage::of_request(request, derive.cost(request)),
                request: Some(request.clone()),
            })
            .collect();
        for fact in self.all() {
            let Fact::Total(total) = fact else { continue };
            if !total.counted
                || requests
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
                folder: None,
                client: None,
                usage: Usage::of_total(total, None),
                request: None,
            });
        }
        self.counted = counted;
    }

    fn matching(
        &self,
        filter: &Filter,
        span: Option<pacer_domain::SlotSpan>,
    ) -> impl Iterator<Item = &Counted> {
        fn fits<T: Ord>(wanted: &Option<BTreeSet<T>>, has: Option<&T>) -> bool {
            wanted
                .as_ref()
                .is_none_or(|any_of| has.is_some_and(|has| any_of.contains(has)))
        }
        self.counted.iter().filter(move |one| {
            fits(&filter.providers, Some(&one.provider))
                && fits(&filter.accounts, one.account.as_ref())
                && fits(&filter.projects, one.project.as_ref())
                && fits(&filter.models, one.model.as_ref())
                && fits(&filter.sessions, one.session.as_ref())
                && fits(&filter.folders, one.folder.as_ref())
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

    fn readings(&self, wanted: impl Fn(UtcMs) -> bool) -> Vec<LimitReading> {
        let (readings, links) = self.told();
        settle_limits(readings.into_iter().filter(|it| wanted(it.at)), &links)
    }

    /// What is stored of limits, and whose each can be.
    fn told(&self) -> (Vec<LimitReading>, AccountLinks) {
        let readings = self.facts.iter().filter_map(|(key, (_, fact))| match fact {
            Fact::Limit(reading) => Some(LimitReading {
                at: self.counts_from(key, fact),
                ..reading.clone()
            }),
            _ => None,
        });
        let readings: Vec<_> = readings.collect();
        let unheard = readings.iter().filter_map(LimitReading::unheard_session);
        let links = AccountLinks::new(self.links()).and_unheard(unheard);
        (readings, links)
    }
}

/// Facts come out of the store by key, so a stable sort leaves them by time and then key.
fn by_time<T>(facts: impl Iterator<Item = T>, at: impl Fn(&T) -> UtcMs) -> Vec<T> {
    let mut facts: Vec<_> = facts.collect();
    facts.sort_by_key(at);
    facts
}

impl Counted {
    fn name(&self, dim: Dim) -> Option<String> {
        match dim {
            Dim::Provider => Some(self.provider.to_string()),
            Dim::Account => self.account.as_ref().map(ToString::to_string),
            Dim::Project => self.project.as_ref().map(ToString::to_string),
            Dim::Model => self.model.as_ref().map(ToString::to_string),
            Dim::Session => self.session.as_ref().map(ToString::to_string),
            Dim::Folder => self.folder.clone(),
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
            let mut groups: BTreeMap<(Bucket, Vec<Option<String>>), Vec<&Counted>> =
                BTreeMap::new();
            for one in state.matching(&query.filter, query.span) {
                let bucket = match query.grain {
                    Grain::Slot => Bucket::Slot(one.at.slot()),
                    Grain::Hour => Bucket::Hour(query.zone.hour_of(one.at)),
                    Grain::Day => Bucket::Day(query.zone.day_of(one.at)),
                    Grain::Month => Bucket::Month(query.zone.day_of(one.at).month()),
                    Grain::Whole => Bucket::Whole,
                };
                let name = |dim: &Dim| match (dim, &one.project) {
                    (Dim::Project, Some(id)) => {
                        Some(query.folded.get(id).unwrap_or(id).to_string())
                    }
                    _ => one.name(*dim),
                };
                let by = query.by.iter().map(name).collect();
                groups.entry((bucket, by)).or_default().push(one);
            }
            let groups = groups.into_iter();
            let rows = groups.filter_map(|((bucket, by), all)| {
                let mut usage = Usage::default();
                all.iter().for_each(|one| usage.add(&one.usage));
                let session = |one: &&Counted| Some((one.provider.clone(), one.session.clone()?));
                let sessions: BTreeSet<_> = all.iter().filter_map(session).collect();
                Some(UsageRow {
                    bucket,
                    by,
                    usage,
                    first: all.iter().map(|one| one.at).min()?,
                    last: all.iter().map(|one| one.at).max()?,
                    sessions: sessions.len() as u64,
                })
            });
            rows.collect()
        })
    }

    fn latest_limits(
        &self,
        account: Option<&AccountId>,
        until: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer(|state| {
            let readings = state.readings(|at| at <= until).into_iter();
            let latest: BTreeMap<_, _> = readings
                .filter(|reading| account.is_none() || reading.account.as_ref() == account)
                .map(|reading| (reading.series(), reading)) // the oldest first: the last one stays
                .collect();
            latest.into_values().collect()
        })
    }

    fn open_limits(&self, now: UtcMs) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer(|state| {
            let mut readings = state.readings(|at| at <= now);
            readings.retain(|reading| reading.resets.is_some_and(|resets| resets > now));
            let last: BTreeMap<_, _> = readings
                .into_iter()
                .map(|reading| {
                    let ends = reading.resets.map(UtcMs::nearest_minute);
                    ((reading.series(), ends), reading)
                })
                .collect();
            last.into_values().collect()
        })
    }

    fn ended_limits(&self, ended: Range<UtcMs>) -> StoreResult<Answer<Vec<EndedLimit>>> {
        self.answer(|state| {
            let (readings, links) = state.told();
            let mut windows: BTreeMap<(LimitId, UtcMs), f64> = BTreeMap::new();
            // Each by itself: of two copies the one that loses has said something too.
            let each = readings.into_iter().map(|one| settle_limits([one], &links));
            for reading in each.flatten() {
                let end = reading.resets.map(UtcMs::nearest_minute);
                let end = end.filter(|end| ended.contains(end));
                if let Some((end, used)) = end.zip(reading.amount.used_fraction()) {
                    let highest = windows.entry((reading.limit(), end)).or_insert(used);
                    *highest = used.max(*highest);
                }
            }
            let windows = windows.into_iter();
            windows
                .map(|((limit, ended), highest)| EndedLimit {
                    limit,
                    ended,
                    highest,
                })
                .collect()
        })
    }

    fn limit_history(
        &self,
        limit: &LimitId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>> {
        self.answer(|state| {
            let mut history = state.readings(|at| at >= since);
            history.retain(|reading| reading.limit() == *limit);
            history
        })
    }

    fn counted(&self, time: Range<UtcMs>, most: usize) -> StoreResult<Answer<CountedPage>> {
        self.answer(|state| {
            let mut requests: Vec<CountedRequest> = state
                .counted
                .iter()
                .filter(|one| time.contains(&one.at))
                .filter_map(|one| {
                    Some(CountedRequest {
                        account: one.account.clone(),
                        request: one.request.clone()?,
                    })
                })
                .collect();
            requests.sort_by(|a, b| {
                let key =
                    |it: &CountedRequest| (it.request.at, Fact::Request(it.request.clone()).key());
                key(a).cmp(&key(b))
            });
            let slot = |it: &CountedRequest| it.request.at.slot();
            let full = requests.get(most.max(1) - 1).map(slot);
            let end = requests
                .iter()
                .position(|it| full.is_some_and(|full| slot(it) > full));
            let more_from = end.map(|end| slot(&requests[end]).start());
            requests.truncate(end.unwrap_or(usize::MAX));
            CountedPage {
                requests,
                more_from,
            }
        })
    }

    fn limit_page(
        &self,
        limit: &LimitId,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>> {
        self.answer(|state| {
            let mut readings = state.readings(|at| time.contains(&at));
            readings.retain(|reading| reading.limit() == *limit);
            let minute = |reading: &LimitReading| reading.at.0.div_euclid(LIMIT_BUCKET_MS);
            let full = readings.get(most.max(1) - 1).map(minute);
            let end = readings
                .iter()
                .position(|it| full.is_some_and(|full| minute(it) > full));
            let more_from = end.map(|end| UtcMs(minute(&readings[end]) * LIMIT_BUCKET_MS));
            readings.truncate(end.unwrap_or(usize::MAX));
            Readings {
                readings,
                more_from,
            }
        })
    }

    fn readings(
        &self,
        account: Option<&AccountId>,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>> {
        self.answer(|state| {
            let mut readings = state.readings(|at| time.contains(&at));
            readings.retain(|reading| reading.account.as_ref() == account);
            let minute = |reading: &LimitReading| reading.at.0.div_euclid(LIMIT_BUCKET_MS);
            let full = readings.get(most.max(1) - 1).map(minute);
            let end = readings
                .iter()
                .position(|it| full.is_some_and(|full| minute(it) > full));
            // Where its minute begins, and not when it was said: a reading that copies make
            // has the time of one of them, and the others of its minute can be earlier.
            let more_from = end.map(|end| UtcMs(minute(&readings[end]) * LIMIT_BUCKET_MS));
            readings.truncate(end.unwrap_or(usize::MAX));
            Readings {
                readings,
                more_from,
            }
        })
    }

    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>> {
        self.answer(|state| {
            let mut sessions: BTreeMap<_, SessionSummary> = BTreeMap::new();
            let mut clients = BTreeMap::new();
            for one in state.matching(&query.filter, query.span) {
                let Some(session) = &one.session else {
                    continue;
                };
                let key = (&one.provider, session);
                let summary = sessions.entry(key).or_insert_with(|| SessionSummary {
                    provider: one.provider.clone(),
                    session: session.clone(),
                    name: state.name_of(&one.provider, session),
                    client: None,
                    first: one.at,
                    last: one.at,
                });
                summary.first = summary.first.min(one.at);
                summary.last = summary.last.max(one.at);
                if let Some(client) = &one.client {
                    let last = clients.entry(key).or_insert((one.at, client));
                    *last = (*last).max((one.at, client));
                }
            }
            for (key, (_, client)) in clients {
                if let Some(summary) = sessions.get_mut(&key) {
                    summary.client.clone_from(client);
                }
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

    fn began_in(
        &self,
        agent: &ProviderId,
        session: &SessionId,
    ) -> StoreResult<Answer<Option<String>>> {
        self.answer(|state| {
            let filter = Filter {
                providers: Some([agent.clone()].into()),
                sessions: Some([session.clone()].into()),
                ..Filter::default()
            };
            let of_session = state.matching(&filter, None);
            let folders = of_session.filter_map(|one| Some((one.at, one.folder.clone()?)));
            folders.min().map(|(_, folder)| folder)
        })
    }

    fn last_own_request(
        &self,
        agent: &ProviderId,
        session: &SessionId,
        until: UtcMs,
        marks: &[Mark],
    ) -> StoreResult<Answer<OwnRequest>> {
        self.answer(|state| {
            let filter = Filter {
                providers: Some([agent.clone()].into()),
                sessions: Some([session.clone()].into()),
                ..Filter::default()
            };
            let mut slots: BTreeMap<Reverse<Slot>, Vec<&Request>> = BTreeMap::new();
            for one in state.matching(&filter, None) {
                if let (Some(request), Some(_), Some(_)) = (&one.request, &one.project, &one.model)
                    && one.at.slot() <= until.slot()
                {
                    slots
                        .entry(Reverse(one.at.slot()))
                        .or_default()
                        .push(request);
                }
            }
            let mut gone = 0;
            for requests in slots.values() {
                gone += requests.len();
                if gone > MOST_OF_HELPERS {
                    return OwnRequest::Further;
                }
                let answers = requests
                    .iter()
                    .filter(|request| request.id.index().is_none());
                let told = answers.filter_map(|request| {
                    // As the copy says that is counted, and not what the others know besides.
                    let key = Fact::Request((*request).clone()).key();
                    let (_, Fact::Request(copy)) = &state.facts[&key] else {
                        return None;
                    };
                    let is_mark =
                        |(name, value): &Mark| copy.extras.get(agent, name) == Some(value);
                    let is_sure = copy.source.as_str() == TRANSCRIPT;
                    let model = request.model.clone().filter(|_| is_sure);
                    (!marks.iter().any(is_mark)).then_some((request.at, model))
                });
                match told.max() {
                    Some((at, Some(model))) => return OwnRequest::Last { model, at },
                    Some(_) => return OwnRequest::Unknown,
                    None => {}
                }
            }
            OwnRequest::Unknown
        })
    }

    fn limit_models(&self) -> StoreResult<Answer<Vec<LimitModel>>> {
        self.answer(|state| state.limit_models.iter().cloned().collect())
    }

    fn account_links(&self) -> StoreResult<Answer<Vec<AccountLink>>> {
        self.answer(|state| by_time(state.links(), |link| link.at))
    }

    fn folders(&self) -> StoreResult<Answer<Vec<FolderLooks>>> {
        self.answer(|state| {
            let mut folders: BTreeMap<_, Vec<_>> = BTreeMap::new();
            for request in state.requests() {
                let Some(folder) = &request.folder else {
                    continue;
                };
                for writer in request.writers() {
                    folders.entry((writer, folder)).or_default();
                }
            }
            let looks = state.all().filter_map(|fact| match fact {
                Fact::Folder(look) => Some(look),
                _ => None,
            });
            for look in by_time(looks, |look| look.at) {
                let folder = folders.entry((&look.writer, &look.folder)).or_default();
                folder.push(look.clone());
            }
            folders
                .into_iter()
                .map(|((writer, folder), looks)| FolderLooks {
                    writer: writer.clone(),
                    folder: folder.clone(),
                    looks,
                })
                .collect()
        })
    }

    fn machines(&self) -> StoreResult<Answer<Vec<MachineObservation>>> {
        self.answer(|state| {
            let machines = state.all().filter_map(|fact| match fact {
                Fact::Machine(machine) => Some(machine.clone()),
                _ => None,
            });
            by_time(machines, |machine| machine.at)
        })
    }

    fn errors(&self, since: UtcMs) -> StoreResult<Answer<Vec<ProviderError>>> {
        self.answer(|state| {
            let errors = state.all().filter_map(|fact| match fact {
                Fact::Error(error) if error.at >= since => Some(error.clone()),
                _ => None,
            });
            settle_errors(errors)
        })
    }

    fn gaps(&self) -> StoreResult<Answer<Vec<Missed>>> {
        self.answer(|state| {
            let mut alike: BTreeMap<_, u64> = BTreeMap::new();
            for of in state.gaps.values() {
                for gap in &of.gaps {
                    let gap = gap.clone();
                    let key = (of.provider.clone(), gap.at, gap.why, gap.client, of.gone);
                    *alike.entry(key).or_default() += gap.lines;
                }
            }
            let alike = alike.into_iter();
            let missed = alike.map(|((provider, at, why, client, gone), lines)| Missed {
                provider,
                gone,
                gap: Gap {
                    at,
                    why,
                    client,
                    lines,
                },
            });
            let mut missed: Vec<_> = missed.collect();
            missed.sort();
            missed
        })
    }

    fn setting(&self, key: &str, scope: &SettingScope) -> StoreResult<Option<SettingChange>> {
        let state = lock(&self.state);
        let mut changes = state.settings.values().map(|(_, change)| change);
        Ok(changes
            .find(|change| change.key == key && change.scope == *scope)
            .cloned())
    }

    fn settings(&self) -> StoreResult<Answer<Vec<SettingChange>>> {
        self.answer(|state| {
            let changes = state.settings.values();
            changes.map(|(_, change)| change.clone()).collect()
        })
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
