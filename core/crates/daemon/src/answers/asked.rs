//! What was used, by whatever somebody asks for. `/v1/usage`.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;

use pacer_api::{
    Asked, Each, Moment, ProjectIs, SCHEMA_VERSION, SessionIs, SubfolderIs, UNATTRIBUTED,
    Understood, UsedRow, When, public_id,
};
use pacer_domain::{AccountId, ModelId, ProjectId, ProviderId, SessionId, SlotSpan, UtcMs};
use pacer_engine::{KnownProjects, sessions_in};
use pacer_ports::{Bucket, Dim, Filter, Revision, StoreResult, UsageQuery, UsageRow};
use serde::Serialize;

use super::question::Question;
use super::subfolders::by_subfolder;
use super::{Answers, Whose};
use crate::routes::Refused;

/// An answer, with no more to ask for. It is made into JSON a row at a time.
pub struct Used {
    now: UtcMs,
    revision: Revision,
    question: Question,
    span: Option<SlotSpan>,
    rows: Vec<UsageRow>,
    projects: Option<Vec<ProjectIs>>,
    sessions: Option<Vec<SessionIs>>,
    subfolders: Option<Vec<SubfolderIs>>,
    understood: Understood,
}

impl Used {
    /// For somebody who may be anybody. What a session is called says what it is about: a
    /// model made it of what the person wrote, or the person did.
    pub fn without_names(mut self) -> Self {
        for session in self.sessions.iter_mut().flatten() {
            session.name = None;
        }
        self
    }

    pub fn answer(&self) -> impl Serialize + '_ {
        let words = self.question.by.iter();
        let words = words.map(|dim| self.question.by_word(*dim));
        let from = self.span.map(|span| span.from.start());
        let to = self.span.map(|span| span.to.start());
        // An end that nobody said is one that no moment has.
        let said = |at: Option<UtcMs>| at.filter(|at| at.0.unsigned_abs() < i64::MAX as u64);
        Asked {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision: self.revision.0,
            from: said(from).map(Moment),
            to: said(to).map(Moment),
            grain: self.question.grain_word(),
            by: words.collect(),
            rows: Each::of(
                self.rows
                    .iter()
                    .map(|row| Ok::<_, Infallible>(self.row(row))),
            ),
            projects: self.projects.as_deref(),
            sessions: self.sessions.as_deref(),
            subfolders: self.subfolders.as_deref(),
            understood: &self.understood,
        }
    }

    fn row<'a>(&self, row: &'a UsageRow) -> UsedRow<'a> {
        let when = match row.bucket {
            Bucket::Whole => When::Whole {},
            Bucket::Month(month) => When::Month { month },
            Bucket::Day(date) => When::Day { date },
            Bucket::Hour(slot) | Bucket::Slot(slot) => When::Begins {
                at: Moment(slot.start()),
            },
        };
        let ids = std::iter::zip(&self.question.by, &row.by);
        let ids = ids.filter_map(|(dim, id)| Some((self.question.by_word(*dim), id.as_deref()?)));
        UsedRow::new(
            when,
            ids.collect(),
            &row.usage,
            row.sessions,
            [row.first, row.last],
        )
    }
}

impl Answers<'_> {
    pub(crate) fn used(&self, question: Question) -> Result<Used, Refused> {
        // Before anything is looked at: what comes meanwhile may be in the answer, and
        // whoever asks for what changed since is told of it once more.
        let revision = self.keep.told(self.store)?;
        let span = question.time.slots(self.zone).map_err(Refused::misasked)?;
        let by = &question.by;
        let mut about = by.iter().chain(question.only.iter().map(|(dim, _)| dim));
        let projects = match about.any(|dim| matches!(dim, Dim::Project | Dim::Session)) {
            true => Some(self.keep.projects(self.store, None)?),
            false => None,
        };
        let (filter, is_nobodys) = self.filter(&question, projects.as_deref())?;
        let mut query = UsageQuery {
            filter,
            span,
            grain: question.grain,
            zone: self.zone.clone(),
            by: by.clone(),
            folded: projects.map(|it| it.folded()).unwrap_or_default(),
        };
        // No filter can name what is not known.
        let is_extra = is_nobodys && !by.contains(&Dim::Account);
        if is_extra {
            query.by.push(Dim::Account);
        }
        let (mut rows, subfolders) = match question.subfolders {
            true => {
                let (rows, subfolders) = by_subfolder(self.store, &query)?;
                (rows, Some(subfolders))
            }
            false => (self.store.usage(&query)?.value, None),
        };
        if let Some(account) = query.by.iter().position(|dim| *dim == Dim::Account) {
            rows.retain(|row| !is_nobodys || row.by[account].is_none());
            for row in &mut rows {
                if is_extra {
                    row.by.pop();
                    continue;
                }
                let id = row.by[account].take().map(AccountId::new);
                let id = id.as_ref().map_or(UNATTRIBUTED, |id| public_id(id));
                row.by[account] = Some(id.to_owned());
            }
        }
        let ids = |dim: Dim| -> Option<BTreeSet<&str>> {
            let column = by.iter().position(|of| *of == dim)?;
            let ids = rows.iter().filter_map(|row| row.by[column].as_deref());
            Some(ids.collect())
        };
        let sessions = match ids(Dim::Session) {
            Some(ids) => Some(self.sessions_named(&ids, query.filter, span)?),
            None => None,
        };
        let projects = match (ids(Dim::Project), &sessions) {
            (None, None) => None,
            (ids, sessions) => {
                let of_sessions = sessions.iter().flatten();
                let of_sessions = of_sessions.filter_map(|it| it.project.as_deref());
                Some(self.projects_named(of_sessions.chain(ids.into_iter().flatten()))?)
            }
        };
        Ok(Used {
            now: self.now,
            revision,
            span,
            projects,
            sessions,
            subfolders,
            understood: self.understood(span)?,
            rows,
            question,
        })
    }

    /// And whether only that counts which no account is known for.
    fn filter(
        &self,
        question: &Question,
        projects: Option<&KnownProjects>,
    ) -> Result<(Filter, bool), Refused> {
        let mut filter = Filter::default();
        let mut is_nobodys = false;
        for (dim, word) in &question.only {
            match dim {
                Dim::Provider => add(&mut filter.providers, ProviderId::new(word)),
                Dim::Model => add(&mut filter.models, ModelId::new(word)),
                Dim::Session => add(&mut filter.sessions, SessionId::new(word)),
                Dim::Folder => add(&mut filter.folders, word.clone()),
                Dim::Project => {
                    let id = ProjectId::new(word);
                    let ids = projects.map_or_else(|| [id.clone()].into(), |it| it.names_of(&id));
                    filter.projects.get_or_insert_default().extend(ids);
                }
                Dim::Account => match self.whose(word)?.map_err(Refused::misasked)? {
                    Whose::Account(account) => add(&mut filter.accounts, account),
                    Whose::Nobody => is_nobodys = true,
                },
            }
        }
        if is_nobodys && filter.accounts.is_some() {
            let why = format!("\"{UNATTRIBUTED}\" goes with no other account\n");
            return Err(Refused::misasked(why));
        }
        Ok((filter, is_nobodys))
    }

    fn sessions_named(
        &self,
        ids: &BTreeSet<&str>,
        filter: Filter,
        span: Option<SlotSpan>,
    ) -> StoreResult<Vec<SessionIs>> {
        let mut named = Vec::new();
        for session in sessions_in(self.store, filter, span)? {
            if !ids.contains(session.session.as_str()) {
                continue;
            }
            let project = match &session.project {
                None => None,
                Some(id) => Some(self.keep.projects(self.store, Some(id))?.shown(id)),
            };
            named.push(SessionIs {
                id: session.session.to_string(),
                name: session.name,
                client: session.client,
                model: session.top_model.map(|model| model.to_string()),
                project,
            });
        }
        Ok(named)
    }

    fn projects_named<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
    ) -> StoreResult<Vec<ProjectIs>> {
        let mut named = BTreeMap::new();
        for id in ids {
            if named.contains_key(id) {
                continue;
            }
            if let Some(place) = self.place(Some(&ProjectId::new(id)))? {
                let project = ProjectIs {
                    id: id.to_owned(),
                    name: place.name,
                    path: place.folder,
                    repository: place.repository,
                };
                named.insert(id, project);
            }
        }
        Ok(named.into_values().collect())
    }
}

fn add<T: Ord>(wanted: &mut Option<BTreeSet<T>>, one: T) {
    wanted.get_or_insert_default().insert(one);
}
