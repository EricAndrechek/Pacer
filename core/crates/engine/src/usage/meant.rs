//! What a person means by a word: which models, projects, sessions it names.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{AccountId, ModelId, ProjectId, ProviderId, SessionId, Zone};
use pacer_ports::{Dim, Filter, Grain, Store, StoreResult, UsageQuery};

use super::{Name, UsageError, session_names};
use crate::projects::KnownProjects;

/// Everything of one kind that the store has usage for, whenever it was.
pub fn held(store: &dyn Store, dim: Dim) -> StoreResult<Vec<String>> {
    let rows = store.usage(&UsageQuery {
        filter: Filter::default(),
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: vec![dim],
        ..UsageQuery::default()
    })?;
    let rows = rows.value.into_iter();
    Ok(rows.filter_map(|mut row| row.by.pop().flatten()).collect())
}

pub type Only = Vec<(Dim, Vec<Name>)>;

pub fn filter(
    store: &dyn Store,
    words: &[(Dim, String)],
    known: Option<&KnownProjects>,
) -> Result<(Filter, Only), UsageError> {
    let mut filter = Filter::default();
    let mut only = Only::new();
    let dims = [
        Dim::Provider,
        Dim::Account,
        Dim::Project,
        Dim::Model,
        Dim::Session,
        Dim::Folder,
    ];
    for dim in dims {
        let words = words.iter().filter(|(of, _)| *of == dim);
        let words: Vec<_> = words.map(|(_, word)| word.as_str()).collect();
        if words.is_empty() {
            continue;
        }
        let there = there_is(store, dim, known)?;
        let mut meant = BTreeSet::new();
        for word in words {
            let found = called(&there, word);
            if found.is_empty() {
                return Err(UsageError::NoSuch {
                    dim,
                    word: word.to_owned(),
                    known: there.iter().map(|name| name.shown().to_owned()).collect(),
                });
            }
            meant.extend(found.into_iter().cloned());
        }
        match dim {
            Dim::Provider => filter.providers = ids(&meant, ProviderId::new),
            Dim::Account => filter.accounts = ids(&meant, AccountId::new),
            Dim::Model => filter.models = ids(&meant, ModelId::new),
            Dim::Session => filter.sessions = ids(&meant, SessionId::new),
            Dim::Folder => filter.folders = ids(&meant, |folder| folder),
            Dim::Project => {
                let shown = meant.iter().map(|name| ProjectId::new(&name.id));
                filter.projects = Some(
                    shown
                        .flat_map(|id| match known {
                            Some(known) => known.names_of(&id),
                            None => [id].into(),
                        })
                        .collect(),
                );
            }
        }
        only.push((dim, meant.into_iter().collect()));
    }
    Ok((filter, only))
}

fn ids<T: Ord>(meant: &BTreeSet<Name>, id: fn(String) -> T) -> Option<BTreeSet<T>> {
    Some(meant.iter().map(|name| id(name.id.clone())).collect())
}

fn there_is(
    store: &dyn Store,
    dim: Dim,
    known: Option<&KnownProjects>,
) -> StoreResult<BTreeSet<Name>> {
    let names = match dim {
        Dim::Session => {
            let query = UsageQuery {
                filter: Filter::default(),
                span: None,
                grain: Grain::Whole,
                zone: Zone::utc(),
                by: vec![],
                ..UsageQuery::default()
            };
            session_names(store, &query)?
        }
        _ => BTreeMap::new(),
    };
    let ids = held(store, dim)?.into_iter();
    Ok(ids
        .map(|id| match (dim, known) {
            (Dim::Project, Some(known)) => {
                let id = ProjectId::new(id);
                let id = known.projects.shown_as(&id).to_string();
                let name = known.name(&id);
                Name { id, name }
            }
            _ => Name {
                name: names.get(&id).cloned(),
                id,
            },
        })
        .collect())
}

/// Those whose id or name is `word`, or else contains it.
pub fn called<'a>(there: &'a BTreeSet<Name>, word: &str) -> Vec<&'a Name> {
    let word = word.to_lowercase();
    let find = |fits: &dyn Fn(&str) -> bool| -> Vec<&'a Name> {
        let fits =
            |name: &&Name| fits(&name.id.to_lowercase()) || fits(&name.shown().to_lowercase());
        there.iter().filter(fits).collect()
    };
    let exact = find(&|name| name == word);
    if exact.is_empty() {
        find(&|name| name.contains(&word))
    } else {
        exact
    }
}
