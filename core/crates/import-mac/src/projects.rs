//! The projects that this store has, and which of them the app's are: the app named one by a
//! folder, which work of other folders could be counted for.

use std::collections::{BTreeMap, HashMap};

use pacer_domain::{
    FolderObservation, ProjectChoice, ProjectId, Projects, SettingScope, UtcMs, WriterId,
};
use pacer_ports::{Deriver, Dim, FolderLooks, Store, UsageQuery};
use pacer_source_claude::mac;

use crate::error::Result;
use crate::old::{OldStore, REQUESTS, filled, int, ms_of};

/// What this store knows of projects.
pub struct Here<'a> {
    rules: &'a dyn Deriver,
    writer: WriterId,
    folders: Vec<FolderLooks>,
    /// Where in `folders` each one of this computer is.
    mine: HashMap<String, usize>,
    held: Vec<ProjectId>,
    choices: Vec<ProjectChoice>,
    pub projects: Projects,
}

impl<'a> Here<'a> {
    pub fn read(store: &dyn Store, rules: &'a dyn Deriver) -> Result<Self> {
        let settings = store.settings()?.value;
        let said = settings
            .iter()
            .filter(|it| it.scope == SettingScope::Everywhere);
        let choices = said.filter_map(ProjectChoice::read).collect();
        let query = UsageQuery {
            by: vec![Dim::Project],
            ..UsageQuery::default()
        };
        let rows = store.usage(&query)?.value.into_iter();
        let held = rows.filter_map(|row| row.by.into_iter().next()?);
        let folders = store.folders()?.value;
        let mine = folders.iter().enumerate();
        let mine = mine.filter(|(_, it)| it.writer == *store.id());
        let mine = mine.map(|(at, it)| (it.folder.clone(), at)).collect();
        let mut here = Self {
            rules,
            writer: store.id().clone(),
            folders,
            mine,
            held: held.map(ProjectId::new).collect(),
            choices,
            projects: Projects::default(),
        };
        here.count_as_one(vec![]);
        Ok(here)
    }

    /// As it is once these are said too.
    pub fn count_as_one(&mut self, choices: Vec<ProjectChoice>) {
        self.choices.extend(choices);
        let looks = self.folders.iter().flat_map(|folder| &folder.looks);
        let looks: Vec<_> = looks.collect();
        self.projects = Projects::new(&looks, &self.held, &self.choices);
    }

    /// The names that a folder of this computer had, each with the time from which on.
    pub fn names(&self, folder: &str) -> Vec<(UtcMs, ProjectId)> {
        let here = self.mine.get(folder).map(|at| &self.folders[*at]);
        let looks: Vec<&FolderObservation> = here.iter().flat_map(|it| &it.looks).collect();
        self.rules.projects(&self.writer, folder, &looks)
    }

    /// The last of them, as it is shown.
    pub fn now(&self, folder: &str) -> Option<ProjectId> {
        let (_, name) = self.names(folder).pop()?;
        Some(self.projects.shown_as(&name).clone())
    }
}

/// For each of the app's projects the names that its work has here, and how much has each.
/// By the two folders that the app wrote down with every request, and not by what was made of
/// those requests: the check does that, and a mistake would show there.
pub type Work = BTreeMap<String, BTreeMap<ProjectId, u64>>;

pub fn work(old: &OldStore, here: &Here) -> Result<Work> {
    let columns = ["ZPROJECTPATH", "ZORIGINALPROJECTPATH", "ZMODEL"];
    let sql = format!(
        "SELECT {}, {} FROM {}",
        old.columns(&REQUESTS, &columns),
        ms_of("ZSAMPLEDAT"),
        REQUESTS.name,
    );
    let mut names: HashMap<String, Vec<(UtcMs, ProjectId)>> = HashMap::new();
    let mut work = Work::new();
    old.each(&sql, [], |row| {
        let (project, folder) = (filled(row, 0)?, filled(row, 1)?);
        let (model, at) = (filled(row, 2)?, int(row, 3)?.map(UtcMs));
        let (Some(project), Some(folder), Some(at)) = (project, folder, at) else {
            return Ok(true);
        };
        if model.as_deref().is_some_and(mac::is_made_up) {
            return Ok(true);
        }
        let names = names
            .entry(folder)
            .or_insert_with_key(|folder| here.names(folder));
        let begun = names.partition_point(|(from, _)| *from <= at);
        if let Some((_, name)) = begun.checked_sub(1).and_then(|last| names.get(last)) {
            let of = work.entry(project).or_default();
            *of.entry(name.clone()).or_default() += 1;
        }
        Ok(true)
    })?;
    Ok(work)
}
