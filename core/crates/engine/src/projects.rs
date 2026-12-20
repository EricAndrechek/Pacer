//! The projects as they are shown.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::settings::is_in;
use pacer_domain::{FolderObservation, FolderState, ProjectId, Projects, UtcMs, projects_of};
use pacer_ports::{Dim, FolderLooks, Store, StoreResult};

use crate::set_up::choices;
use crate::usage::{Name, called, held};

/// A store counts by the name each folder gives;
/// which of these are one project is found out here, so that nothing has to be
/// counted again when that changes.
pub struct KnownProjects {
    pub projects: Projects,
    names: BTreeMap<String, String>,
    /// Where each is on this computer.
    here: BTreeMap<ProjectId, Here>,
}

struct Here {
    /// The folder that was looked at last.
    folder: String,
    /// That one, and where copies of it are.
    all: BTreeSet<String>,
    /// What `folder` was found to be, where anybody could tell.
    state: Option<FolderState>,
}

impl KnownProjects {
    pub fn read(store: &dyn Store) -> StoreResult<Self> {
        let folders = store.folders()?.value;
        let looks: Vec<&FolderObservation> =
            folders.iter().flat_map(|folder| &folder.looks).collect();
        let held: Vec<_> = held(store, Dim::Project)?
            .into_iter()
            .map(ProjectId::new)
            .collect();
        let projects = Projects::new(&looks, &held, &choices(store)?);

        let machines = store.machines()?.value;
        let called = |writer: &str| {
            let name = machines
                .iter()
                .rev()
                .filter(|machine| machine.writer.as_str() == writer)
                .find_map(|machine| machine.name.clone());
            name.unwrap_or_else(|| {
                if writer == store.id().as_str() {
                    "this machine".to_owned()
                } else {
                    format!("machine {}", writer.chars().take(8).collect::<String>())
                }
            })
        };
        let this_one = folders.iter().filter(|it| it.writer == *store.id());
        let here = here(this_one, &projects);
        let folder = |id: &ProjectId| Some(here.get(id)?.folder.as_str());
        let names = projects.display_names(folder, called).into_iter();
        let names = names.map(|(id, name)| (id.to_string(), name)).collect();
        Ok(Self {
            projects,
            names,
            here,
        })
    }

    /// The project that requests of project `id` are shown under.
    pub fn shown(&self, id: &ProjectId) -> String {
        self.projects.shown_as(id).to_string()
    }

    /// Whether `id` was there when this was read.
    pub fn has(&self, id: &str) -> bool {
        self.names.contains_key(id)
    }

    /// The folder of project `id` on this computer: of its repository, when it has one.
    pub fn folder(&self, id: &str) -> Option<&str> {
        let here = self.here.get(&ProjectId::new(id))?;
        Some(&here.folder)
    }

    /// What was at that folder when somebody looked last.
    pub fn state(&self, id: &str) -> Option<&FolderState> {
        self.here.get(&ProjectId::new(id))?.state.as_ref()
    }

    /// The projects that are in one of these folders of this computer, or in one like a
    /// pattern among them.
    pub fn inside<'a>(&'a self, folders: &'a [String]) -> impl Iterator<Item = ProjectId> + 'a {
        let is_in_one = |place: &String| folders.iter().any(|folder| is_in(place, folder));
        let here = self.here.iter();
        here.filter(move |(_, here)| here.all.iter().any(is_in_one))
            .map(|(id, _)| id.clone())
    }

    /// Those that are called `word`, or else have it in what they are called or in their id.
    /// The names that count for another project come last: only where no project is called so.
    pub fn called(&self, word: &str) -> Vec<Name> {
        let shown = self.names.iter().map(|(id, name)| Name {
            id: id.clone(),
            name: Some(name.clone()),
        });
        let shown = shown.collect();
        let found = called(&shown, word);
        if !found.is_empty() {
            return found.into_iter().cloned().collect();
        }
        let others = self.folded().into_keys().map(|id| Name {
            name: id.as_str().rsplit('/').next().map(str::to_owned),
            id: id.to_string(),
        });
        let others = others.collect();
        called(&others, word).into_iter().cloned().collect()
    }

    /// Where the repository of project `id` comes from, as `host/path`.
    pub fn address(&self, id: &str) -> Option<&str> {
        let id = ProjectId::new(id);
        let project = self.projects.all().get(&id)?;
        id.is_address().then_some(project.place.as_str())
    }

    pub fn name(&self, id: &str) -> Option<String> {
        self.names.get(id).cloned()
    }

    /// Every project that is told under another's name, for [`pacer_ports::UsageQuery::folded`].
    pub fn folded(&self) -> BTreeMap<ProjectId, ProjectId> {
        let projects = self.projects.all().iter();
        let pairs = projects.flat_map(|(shown, project)| {
            let others = project.names.iter().filter(move |name| *name != shown);
            others.map(move |name| (name.clone(), shown.clone()))
        });
        pairs.collect()
    }

    /// Every name that project `id` is counted under, its own among them.
    pub fn names_of(&self, id: &ProjectId) -> BTreeSet<ProjectId> {
        let project = self.projects.all().get(id);
        project.map_or_else(|| [id.clone()].into(), |project| project.names.clone())
    }
}

/// A worktree is somewhere in its repository's project, so the repository is what is
/// told, and of several copies the one that was looked at last.
fn here<'f>(
    folders: impl Iterator<Item = &'f FolderLooks>,
    projects: &Projects,
) -> BTreeMap<ProjectId, Here> {
    let mut found = BTreeMap::new();
    let mut states: BTreeMap<&str, (UtcMs, FolderState)> = BTreeMap::new();
    for folder in folders {
        if let Some(look) = folder.looks.last() {
            let (place, state) = match &look.repository {
                // It stands, also around a folder in it that is gone.
                Some(repository) => (&repository.main, FolderState::Repository),
                None => (&look.folder, look.state.clone()),
            };
            let told = (look.at, state);
            let known = states.entry(place).or_insert_with(|| told.clone());
            *known = told.max(known.clone());
        }
        let looks: Vec<_> = folder.looks.iter().collect();
        // What is there now. Where a project was before another took its place is no help.
        let Some((_, id)) = projects_of(&folder.writer, &folder.folder, &looks).pop() else {
            continue;
        };
        let (name, id) = (&id, projects.shown_as(&id));
        if name.is_of_agents() {
            continue;
        }
        let seen = looks.iter().rev().find(|look| look.repository.is_some());
        let repository = seen.and_then(|look| look.repository.as_ref());
        let place = match repository {
            Some(repository) => repository.main.as_str(),
            None => match name.on_machine() {
                Some((_, place)) => place,
                None => continue, // gone before anyone looked: others say where it is
            },
        };
        let lasting = !seen.is_some_and(|look| look.temporary);
        // One that somebody joined with it is somewhere else.
        let order = (name == id, lasting, seen.map(|look| look.at));
        let (best, here) = found.entry(id.clone()).or_insert_with(|| {
            let here = Here {
                folder: place.to_owned(),
                all: BTreeSet::new(),
                state: None,
            };
            (order, here)
        });
        here.all.insert(place.to_owned());
        if order > *best {
            *best = order;
            here.folder = place.to_owned();
        }
    }
    let found = found.into_iter().map(|(id, (_, mut here))| {
        here.state = states.remove(&*here.folder).map(|(_, state)| state);
        (id, here)
    });
    found.collect()
}
