//! The projects as they are shown.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{FolderObservation, ProjectId, Projects, projects_of};
use pacer_ports::{Dim, FolderLooks, Store, StoreResult};

use crate::usage::held;

/// A store counts by the name each folder gives;
/// which of these are one project is found out here, so that nothing has to be
/// counted again when that changes.
pub struct KnownProjects {
    pub projects: Projects,
    names: BTreeMap<String, String>,
    /// Where each is on this computer, and the folder that was looked at last.
    here: BTreeMap<String, String>,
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
        // What a person says about two projects is kept as a setting
        // (`ProjectChoice`). No command asks for it yet.
        let projects = Projects::new(&looks, &held, &[]);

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
        let names = projects.display_names(called).into_iter();
        let names = names.map(|(id, name)| (id.to_string(), name)).collect();
        let this_one = folders.iter().filter(|it| it.writer == *store.id());
        let here = here(this_one, &projects);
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
        self.here.get(id).map(String::as_str)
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
) -> BTreeMap<String, String> {
    let mut newest = BTreeMap::new();
    for folder in folders {
        let looks: Vec<_> = folder.looks.iter().collect();
        // What is there now. Where a project was before another took its place is no help.
        let Some((_, id)) = projects_of(&folder.writer, &folder.folder, &looks).pop() else {
            continue;
        };
        let id = projects.shown_as(&id);
        if id.is_of_agents() {
            continue;
        }
        let seen = looks.iter().rev().find(|look| look.repository.is_some());
        let repository = seen.and_then(|look| look.repository.as_ref());
        let place = match repository {
            Some(repository) => repository.main.as_str(),
            None => match id.on_machine() {
                Some((_, place)) => place,
                None => continue, // gone before anyone looked: others say where it is
            },
        };
        let lasting = !seen.is_some_and(|look| look.temporary);
        let order = (lasting, seen.map(|look| look.at));
        let best = newest
            .entry(id.to_string())
            .or_insert_with(|| (order, place.to_owned()));
        if order > best.0 {
            *best = (order, place.to_owned());
        }
    }
    let newest = newest.into_iter();
    newest.map(|(id, (_, place))| (id, place)).collect()
}
