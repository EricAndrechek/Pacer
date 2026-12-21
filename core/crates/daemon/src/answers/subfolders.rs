//! `/v1/usage?by=subfolder`: by where in its project an agent ran, whichever worktree that
//! was in.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use pacer_api::SubfolderIs;
use pacer_domain::{Inside, ProjectId};
use pacer_engine::KnownProjects;
use pacer_ports::{Bucket, Dim, Store, StoreResult, UsageQuery, UsageRow};

type By = Vec<Option<String>>;

#[derive(Default)]
struct Found {
    /// On this computer.
    paths: BTreeSet<String>,
    worktrees: BTreeSet<String>,
}

/// The rows of `query`, which has [`Dim::Folder`] in its `by`, with where each folder is in
/// its project in the place of that folder, and what is to be said of those.
pub(super) fn by_subfolder(
    store: &dyn Store,
    query: &UsageQuery,
) -> StoreResult<(Vec<UsageRow>, Vec<SubfolderIs>)> {
    let places = places(store)?;
    let folder = query.by.iter().position(|dim| *dim == Dim::Folder);
    let asked = query.by.len();
    let mut query = query.clone();
    // A session can have been in two folders that are one here, so it is counted here.
    query.by.extend([Dim::Provider, Dim::Session]);

    let mut rows: BTreeMap<(Bucket, By), (UsageRow, BTreeSet<By>)> = BTreeMap::new();
    let mut found: BTreeMap<String, Found> = BTreeMap::new();
    for mut row in store.usage(&query)?.value {
        let session = row.by.split_off(asked);
        if let Some(column) = folder.and_then(|column| row.by.get_mut(column))
            && let Some(name) = column.take()
        {
            let place = places.get(&name);
            let (inside, is_here) = place
                .cloned()
                .unwrap_or_else(|| (Inside::of(&name, &[]), true));
            let found = found.entry(inside.subfolder.clone()).or_default();
            if is_here && !inside.path.is_empty() {
                found.paths.insert(inside.path);
            }
            found.worktrees.extend(inside.worktree);
            *column = Some(inside.subfolder);
        }
        let is_known = session.last().is_some_and(Option::is_some);
        let session = is_known.then_some(session);
        match rows.entry((row.bucket, row.by.clone())) {
            Entry::Vacant(entry) => {
                entry.insert((row, session.into_iter().collect()));
            }
            Entry::Occupied(mut entry) => {
                let (sum, sessions) = entry.get_mut();
                sum.usage.add(&row.usage);
                sum.first = sum.first.min(row.first);
                sum.last = sum.last.max(row.last);
                sessions.extend(session);
            }
        }
    }
    let rows = rows.into_values().map(|(mut row, sessions)| {
        row.sessions = sessions.len() as u64;
        row
    });
    let found = found.into_iter().map(|(id, found)| SubfolderIs {
        id,
        path: found.paths.into_iter().next(),
        worktrees: found.worktrees.len() as u64,
    });
    Ok((rows.collect(), found.collect()))
}

/// In how many worktrees each project was used, besides its repository: all the worktrees
/// that [`by_subfolder`] counts for its subfolders, of all time, each once.
pub(super) fn worktrees(
    store: &dyn Store,
    known: &KnownProjects,
) -> StoreResult<BTreeMap<ProjectId, usize>> {
    let places = places(store)?;
    let query = UsageQuery {
        by: vec![Dim::Project, Dim::Folder],
        ..UsageQuery::default()
    };
    let mut found: BTreeMap<ProjectId, BTreeSet<String>> = BTreeMap::new();
    for row in store.usage(&query)?.value {
        let [Some(project), Some(folder)] = &row.by[..] else {
            continue;
        };
        let inside = places.get(folder).map(|(inside, _)| inside.clone());
        let inside = inside.unwrap_or_else(|| Inside::of(folder, &[]));
        if let Some(worktree) = inside.worktree {
            let shown = known.shown(&ProjectId::new(project));
            found
                .entry(ProjectId::new(shown))
                .or_default()
                .insert(worktree);
        }
    }
    let found = found
        .into_iter()
        .map(|(id, worktrees)| (id, worktrees.len()));
    Ok(found.collect())
}

/// Every folder somebody looked at, and whether it is one of this computer. Of two
/// computers' at one path it is this one's.
fn places(store: &dyn Store) -> StoreResult<BTreeMap<String, (Inside, bool)>> {
    let mut places = BTreeMap::new();
    for folder in store.folders()?.value {
        let is_here = folder.writer == *store.id();
        if is_here || !places.contains_key(&folder.folder) {
            let looks: Vec<_> = folder.looks.iter().collect();
            let inside = Inside::of(&folder.folder, &looks);
            places.insert(folder.folder, (inside, is_here));
        }
    }
    Ok(places)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use pacer_domain::{
        Extras, Fact, FolderObservation, FolderState, ProviderId, Repository, Request, SessionId,
        UtcMs,
    };
    use pacer_ports::testing::{FlatRules, MemoryStore};
    use pacer_ports::{Batch, WriterRole};

    use super::*;
    use crate::testing::request;

    fn look(store: &MemoryStore, folder: &str, top: &str, subpath: &str) -> Fact {
        FolderObservation {
            provider: ProviderId::new("agent-a"),
            writer: store.id().clone(),
            at: UtcMs(0),
            folder: folder.to_owned(),
            state: FolderState::Repository,
            temporary: false,
            repository: Some(Repository {
                main: "/w/app".to_owned(),
                top: top.to_owned(),
                subpath: subpath.to_owned(),
                ..Repository::default()
            }),
            extras: Extras::default(),
        }
        .into()
    }

    #[test]
    fn the_worktrees_of_a_repository_are_one_and_a_session_in_two_of_them_is_one() {
        let store = MemoryStore::default();
        let made = |id: &str, at: i64, folder: &str, session: &str| -> Fact {
            let request = Request {
                session: Some(SessionId::new(session)),
                ..request(store.id(), id, at, Some(folder))
            };
            request.into()
        };
        let facts = vec![
            look(&store, "/w/app/web", "/w/app", "web"),
            look(&store, "/w/two/web", "/w/two", "web"),
            look(&store, "/w/app", "/w/app", ""),
            made("r1", 1000, "/w/app/web", "s1"),
            made("r2", 3000, "/w/two/web", "s1"),
            made("r3", 2000, "/w/app/.worktrees/three/web", "s2"),
            made("r4", 4000, "/w/app", "s1"),
        ];
        let batch = Batch {
            facts,
            ..Batch::default()
        };
        let mut ledger = store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &FlatRules::default()).unwrap();

        let query = UsageQuery {
            by: vec![Dim::Folder],
            ..UsageQuery::default()
        };
        let (rows, subfolders) = by_subfolder(&store, &query).unwrap();
        let rows = rows.iter().map(|row| {
            let name = row.by[0].as_deref().unwrap();
            (
                name,
                row.usage.requests,
                row.sessions,
                row.first.0,
                row.last.0,
            )
        });
        let rows: Vec<_> = rows.collect();
        assert_eq!(rows, [("", 1, 1, 4000, 4000), ("web", 3, 2, 1000, 3000)]);
        let is = |id: &str, path: &str, worktrees| SubfolderIs {
            id: id.to_owned(),
            path: Some(path.to_owned()),
            worktrees,
        };
        assert_eq!(
            subfolders,
            [is("", "/w/app", 0), is("web", "/w/app/web", 2)]
        );
    }
}
