//! The projects as they are shown.

use std::collections::BTreeMap;

use pacer_domain::{FolderObservation, ProjectId, Projects, Usage};
use pacer_ports::{Bucket, Dim, Store, StoreResult, UsageRow};

use super::meant::held;

/// A store counts by the name each folder gives;
/// which of these are one project is found out here, so that nothing has to be
/// counted again when that changes.
pub struct KnownProjects {
    pub projects: Projects,
    names: BTreeMap<String, String>,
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
        Ok(Self { projects, names })
    }

    pub fn name(&self, id: &str) -> Option<String> {
        self.names.get(id).cloned()
    }

    /// Adds up the rows of projects that are one.
    pub fn fold(&self, rows: Vec<UsageRow>, by: &[Dim]) -> Vec<UsageRow> {
        let mut sums: BTreeMap<(Bucket, Vec<Option<String>>), Usage> = BTreeMap::new();
        for row in rows {
            let shown = std::iter::zip(by, row.by).map(|(dim, id)| match dim {
                Dim::Project => id.map(|id| {
                    let id = ProjectId::new(id);
                    self.projects.shown_as(&id).to_string()
                }),
                _ => id,
            });
            let key = (row.bucket, shown.collect());
            sums.entry(key).or_default().add(&row.usage);
        }
        sums.into_iter()
            .map(|((bucket, by), usage)| UsageRow { bucket, by, usage })
            .collect()
    }
}
