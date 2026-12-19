//! How much was used, by whom and for what, and what it cost.

mod meant;

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;

use pacer_domain::{Day, SlotSpan, Usage, Zone};
use pacer_ports::{
    Bucket, Dim, Grain, Revision, SessionQuery, Store, StoreError, StoreResult, UsageQuery,
};

pub(crate) use meant::{called, held};

use crate::projects::KnownProjects;

#[derive(Debug, Clone)]
pub struct Question {
    /// The first and the last day, both included. `None` is all there is.
    pub days: Option<(Day, Day)>,
    pub grain: Grain,
    /// Whose days and months.
    pub zone: Zone,
    pub by: Vec<Dim>,
    /// Only what these words name, as a person writes them: a whole id or name, or
    /// any part of one, in any case. Several for one [`Dim`] add up.
    pub only: Vec<(Dim, String)>,
}

impl Question {
    /// Its days, as the store has them.
    pub fn span(&self) -> Option<SlotSpan> {
        self.days.map(|(first, last)| SlotSpan {
            from: self.zone.slots_of(first).from,
            to: self.zone.slots_of(last).to,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub as_of: Revision,
    /// By time, the oldest first, and at one time the most expensive first.
    pub rows: Vec<Row>,
    pub total: Usage,
    /// Models with requests that have no known price, which no cost here has in it.
    /// `None` is for requests that name no model.
    pub unpriced: Vec<(Option<String>, u64)>,
    /// What the words of [`Question::only`] turned out to mean.
    pub only: Vec<(Dim, Vec<Name>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub bucket: Bucket,
    /// One for each of the question's `by`, in its order. `None`: not known.
    pub by: Vec<Option<Name>>,
    pub usage: Usage,
}

/// What something is called.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Name {
    /// Stays the same, and is what to compare.
    pub id: String,
    /// What people call it, where that is something else. Can change.
    pub name: Option<String>,
}

impl Name {
    pub fn shown(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageError {
    Store(StoreError),
    /// Nothing is called that. An empty answer would look like an unused model.
    NoSuch {
        dim: Dim,
        word: String,
        /// What there is instead.
        known: Vec<String>,
    },
}

impl From<StoreError> for UsageError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => error.fmt(f),
            Self::NoSuch { word, .. } => write!(f, "nothing is called “{word}”"),
        }
    }
}

impl std::error::Error for UsageError {}

/// Answers `question` from what the store has.
pub fn usage(store: &dyn Store, question: &Question) -> Result<Report, UsageError> {
    // An answer takes several looks at the store, and somebody may write between
    // two of them. Then it is asked once more, not forever.
    for _ in 0..2 {
        let before = store.revision()?;
        let report = ask(store, question)?;
        if store.revision()? == before {
            return Ok(report);
        }
    }
    ask(store, question)
}

fn ask(store: &dyn Store, question: &Question) -> Result<Report, UsageError> {
    let projects_matter = question.by.contains(&Dim::Project)
        || question.only.iter().any(|(dim, _)| *dim == Dim::Project);
    let known = if projects_matter {
        Some(KnownProjects::read(store)?)
    } else {
        None
    };
    let (filter, only) = meant::filter(store, &question.only, known.as_ref())?;
    let span = question.span();
    let query = UsageQuery {
        filter,
        span,
        grain: question.grain,
        zone: question.zone.clone(),
        by: question.by.clone(),
        folded: known
            .as_ref()
            .map(KnownProjects::folded)
            .unwrap_or_default(),
    };

    let answer = store.usage(&query)?;
    let rows = answer.value;
    let mut total = Usage::default();
    rows.iter().for_each(|row| total.add(&row.usage));

    let session_names = if question.by.contains(&Dim::Session) {
        session_names(store, &query)?
    } else {
        BTreeMap::new()
    };
    let name = |dim: Dim, id: String| Name {
        name: match (dim, &known) {
            (Dim::Session, _) => session_names.get(&id).cloned(),
            (Dim::Project, Some(known)) => known.name(&id),
            _ => None,
        },
        id,
    };
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|row| Row {
            bucket: row.bucket,
            by: std::iter::zip(&question.by, row.by)
                .map(|(dim, id)| id.map(|id| name(*dim, id)))
                .collect(),
            usage: row.usage,
        })
        .collect();
    rows.sort_by(|a, b| {
        let order = |row: &Row| (row.bucket, Reverse(weight(&row.usage)));
        order(a).cmp(&order(b)).then_with(|| a.by.cmp(&b.by))
    });

    Ok(Report {
        as_of: answer.as_of,
        rows,
        total,
        unpriced: unpriced(store, query)?,
        only,
    })
}

/// What makes one group more than another: its cost, and where that is not known
/// its tokens.
pub fn weight(usage: &Usage) -> impl Ord + use<> {
    (usage.cost.all(), usage.tokens.all(), usage.requests)
}

fn unpriced(store: &dyn Store, query: UsageQuery) -> StoreResult<Vec<(Option<String>, u64)>> {
    let models = store.usage(&UsageQuery {
        grain: Grain::Whole,
        by: vec![Dim::Model],
        ..query
    })?;
    let models = models.value.into_iter();
    Ok(models
        .filter(|row| row.usage.unpriced > 0)
        .map(|mut row| (row.by.pop().flatten(), row.usage.unpriced))
        .collect())
}

fn session_names(store: &dyn Store, query: &UsageQuery) -> StoreResult<BTreeMap<String, String>> {
    let sessions = store.sessions(&SessionQuery {
        filter: query.filter.clone(),
        span: query.span,
        limit: usize::MAX,
        after: None,
    })?;
    let sessions = sessions.value.into_iter();
    Ok(sessions
        .filter_map(|session| Some((session.session.to_string(), session.name?)))
        .collect())
}

#[cfg(test)]
mod tests;
