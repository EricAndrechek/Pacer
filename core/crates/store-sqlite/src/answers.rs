//! How much was used, and the sessions it was used in: from the sums.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use pacer_domain::{ProviderId, SessionEvent, SessionEventKind, SessionId, Slot, Usage, UtcMs};
use pacer_ports::{Bucket, Dim, Filter, Grain, SessionQuery, SessionSummary, UsageQuery, UsageRow};
use rusqlite::{Connection, Row};

use crate::error::Result;
use crate::sums::{self, usage_columns};
use crate::{records, subject, texts};

/// Whose and what a row of `usage` is, as numbers of texts; 0 when it is not known.
/// Every text has one number, so equal numbers are equal names.
#[derive(Debug, Clone, Copy)]
struct Of {
    provider: i64,
    account: i64,
    project: i64,
    model: i64,
    session: i64,
}

impl Of {
    fn dim(&self, dim: Dim) -> i64 {
        match dim {
            Dim::Provider => self.provider,
            Dim::Account => self.account,
            Dim::Project => self.project,
            Dim::Model => self.model,
            Dim::Session => self.session,
        }
    }
}

/// A [`Filter`] and a span, in the store's numbers.
struct Wanted {
    providers: Option<BTreeSet<i64>>,
    accounts: Option<BTreeSet<i64>>,
    projects: Option<BTreeSet<i64>>,
    models: Option<BTreeSet<i64>>,
    sessions: Option<BTreeSet<i64>>,
    from: i64,
    to: i64,
}

impl Wanted {
    fn new(db: &Connection, filter: &Filter, span: Option<pacer_domain::SlotSpan>) -> Result<Self> {
        fn ids<'t>(
            db: &Connection,
            texts: Option<impl Iterator<Item = &'t str>>,
        ) -> Result<Option<BTreeSet<i64>>> {
            let find = |texts: &mut dyn Iterator<Item = &'t str>| {
                texts
                    .filter_map(|text| texts::find(db, text).transpose())
                    .collect()
            };
            texts.map(|mut texts| find(&mut texts)).transpose()
        }
        let Filter {
            providers,
            accounts,
            projects,
            models,
            sessions,
        } = filter;
        Ok(Self {
            providers: ids(
                db,
                providers
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            accounts: ids(
                db,
                accounts
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            projects: ids(
                db,
                projects
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            models: ids(
                db,
                models.as_ref().map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            sessions: ids(
                db,
                sessions
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            from: span.map_or(i64::MIN, |span| span.from.0),
            to: span.map_or(i64::MAX, |span| span.to.0),
        })
    }

    fn fits(&self, of: &Of) -> bool {
        let fits = |wanted: &Option<BTreeSet<i64>>, id| {
            wanted.as_ref().is_none_or(|ids| ids.contains(&id))
        };
        fits(&self.providers, of.provider)
            && fits(&self.accounts, of.account)
            && fits(&self.projects, of.project)
            && fits(&self.models, of.model)
            && fits(&self.sessions, of.session)
    }

    /// Goes through the rows of `usage` that match. `columns` come after the first three.
    fn each(
        &self,
        db: &Connection,
        columns: &str,
        mut each: impl FnMut(Slot, Of, &Row) -> Result<()>,
    ) -> Result<()> {
        let mut works = Works::default();
        let mut visit = |row: &Row| {
            let mut of = works.of(db, row.get(1)?)?;
            of.account = row.get(2)?;
            if self.fits(&of) {
                each(Slot(row.get(0)?), of, row)
            } else {
                Ok(())
            }
        };
        let span = "slot >= ?1 AND slot < ?2";
        let Some(sessions) = &self.sessions else {
            let sql = format!("SELECT slot, work, account, {columns} FROM usage WHERE {span}");
            let mut select = db.prepare_cached(&sql)?;
            let mut rows = select.query([self.from, self.to])?;
            while let Some(row) = rows.next()? {
                visit(row)?;
            }
            return Ok(());
        };
        let sql = format!(
            "SELECT slot, work, account, {columns} FROM work CROSS JOIN usage ON usage.work = work.id \
             WHERE {span} AND work.session = ?3"
        );
        let mut select = db.prepare_cached(&sql)?;
        for session in sessions {
            let mut rows = select.query([self.from, self.to, *session])?;
            while let Some(row) = rows.next()? {
                visit(row)?;
            }
        }
        Ok(())
    }
}

/// What was looked up of `work`.
#[derive(Default)]
struct Works(HashMap<i64, Of>);

impl Works {
    fn of(&mut self, db: &Connection, work: i64) -> Result<Of> {
        if let Some(of) = self.0.get(&work) {
            return Ok(*of);
        }
        let sql = "SELECT work.provider, session, coalesce(model.name, 0), coalesce(project, 0) \
                   FROM work LEFT JOIN model ON model.id = work.model \
                   LEFT JOIN place ON place.id = work.place WHERE work.id = ?1";
        let of = db.prepare_cached(sql)?.query_row([work], |row| {
            Ok(Of {
                provider: row.get(0)?,
                account: 0,
                project: row.get(3)?,
                model: row.get(2)?,
                session: row.get(1)?,
            })
        })?;
        self.0.insert(work, of);
        Ok(of)
    }
}

/// Texts by their numbers, each read once.
#[derive(Default)]
struct Names(HashMap<i64, String>);

impl Names {
    fn name(&mut self, db: &Connection, id: i64) -> Result<String> {
        if let Some(name) = self.0.get(&id) {
            return Ok(name.clone());
        }
        let name = texts::read(db, id)?;
        self.0.insert(id, name.clone());
        Ok(name)
    }
}

/// See [`pacer_ports::Views::usage`].
pub fn usage(db: &Connection, query: &UsageQuery) -> Result<Vec<UsageRow>> {
    let wanted = Wanted::new(db, &query.filter, query.span)?;
    let mut sums: BTreeMap<Bucket, HashMap<Vec<i64>, Usage>> = BTreeMap::new();
    let mut last: Option<(Slot, Bucket)> = None;
    let mut key = Vec::new();
    wanted.each(db, usage_columns!(), |slot, of, row| {
        let bucket = match last {
            Some((same, bucket)) if same == slot => bucket,
            // Every moment of a slot is in the same day: see pacer_domain's time.rs.
            _ => match query.grain {
                Grain::Slot => Bucket::Slot(slot),
                Grain::Day => Bucket::Day(query.zone.day_of(slot.start())),
                Grain::Month => Bucket::Month(query.zone.day_of(slot.start()).month()),
                Grain::Whole => Bucket::Whole,
            },
        };
        last = Some((slot, bucket));
        key.clear();
        key.extend(query.by.iter().map(|dim| of.dim(*dim)));
        let usage = sums::usage(row, 3)?;
        let groups = sums.entry(bucket).or_default();
        match groups.get_mut(&key) {
            Some(sum) => sum.add(&usage),
            None => drop(groups.insert(key.clone(), usage)),
        }
        Ok(())
    })?;
    let (mut names, mut answer) = (Names::default(), Vec::new());
    for (bucket, groups) in sums {
        let mut rows = Vec::with_capacity(groups.len());
        for (key, usage) in groups {
            let name = |id| (id != 0).then(|| names.name(db, id)).transpose();
            let by = key.into_iter().map(name).collect::<Result<_>>()?;
            rows.push(UsageRow { bucket, by, usage });
        }
        rows.sort_by(|one, other| one.by.cmp(&other.by));
        answer.append(&mut rows);
    }
    Ok(answer)
}

/// See [`pacer_ports::Views::sessions`].
pub fn sessions(db: &Connection, query: &SessionQuery) -> Result<Vec<SessionSummary>> {
    let wanted = Wanted::new(db, &query.filter, query.span)?;
    let mut spans: HashMap<(i64, i64), (i64, i64)> = HashMap::new();
    wanted.each(db, "first, last", |_, of, row| {
        if of.session != 0 {
            let (first, last): (i64, i64) = (row.get(3)?, row.get(4)?);
            let span = spans
                .entry((of.provider, of.session))
                .or_insert((first, last));
            *span = (span.0.min(first), span.1.max(last));
        }
        Ok(())
    })?;
    let after = query.after.as_ref();
    let mut sessions: Vec<_> = spans.into_iter().collect();
    sessions.retain(|(_, (_, last))| after.is_none_or(|(Reverse(after), ..)| *last <= after.0));
    // Names are read only of those that can be on the page: for most, when the session
    // was last used says that it is not.
    sessions.sort_by_key(|(_, (_, last))| Reverse(*last));
    let mut page = Vec::new();
    for ((provider, session), (first, last)) in sessions {
        let is_full = page.len() >= query.limit;
        if is_full
            && page
                .last()
                .is_none_or(|end: &SessionSummary| end.last.0 != last)
        {
            break;
        }
        let summary = SessionSummary {
            provider: ProviderId::new(texts::read(db, provider)?),
            session: SessionId::new(texts::read(db, session)?),
            name: None,
            first: UtcMs(first),
            last: UtcMs(last),
            usage: Usage::default(),
        };
        if after.is_none_or(|after| summary.place() > *after) {
            page.push(summary);
        }
    }
    page.sort_by_cached_key(SessionSummary::place);
    page.truncate(query.limit);
    for summary in &mut page {
        let filter = Filter {
            providers: Some([summary.provider.clone()].into()),
            sessions: Some([summary.session.clone()].into()),
            ..query.filter.clone()
        };
        let its_own = Wanted::new(db, &filter, query.span)?;
        its_own.each(db, usage_columns!(), |_, _, row| {
            summary.usage.add(&sums::usage(row, 3)?);
            Ok(())
        })?;
        let about = subject::session(&summary.provider, &summary.session);
        let events = records::about::<SessionEvent>(db, "session", &about)?;
        let mut names = events.into_iter().map(|(_, event)| event);
        let last = names.rfind(|event| event.event == SessionEventKind::Named);
        summary.name = last.and_then(|event| event.name);
    }
    Ok(page)
}
