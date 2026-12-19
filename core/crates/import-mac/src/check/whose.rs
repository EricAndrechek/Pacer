//! Whose each request is, and in which project, here and in the app.

use std::collections::{BTreeMap, HashMap};

use pacer_domain::{
    AccountId, AccountLinks, FolderObservation, ProjectId, Projects, Request, UtcMs,
};
use pacer_ports::{Deriver, Dim, Filter, Grain, Store, UsageQuery};
use pacer_source_claude::mac;

use crate::error::Result;
use crate::old::OldStore;
use crate::requests::samples;

/// Requests of the old file by whether the same account has them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Whose {
    pub same: u64,
    pub another: u64,
    /// The app knew whose, and nobody is known here.
    pub nobody_here: u64,
    /// The other way round.
    pub nobody_there: u64,
}

/// The project here in which requests of one of the app's projects are, by the name it is
/// shown under. `None` for those without a folder.
pub type Landed = Option<ProjectId>;

type Map = BTreeMap<String, BTreeMap<Landed, u64>>;

pub fn check(
    old: &OldStore,
    store: &dyn Store,
    rules: &dyn Deriver,
    owners: &AccountLinks,
) -> Result<(Whose, Map)> {
    let folders = store.folders()?.value;
    let looks: Vec<_> = folders.iter().flat_map(|folder| &folder.looks).collect();
    let projects = Projects::new(&looks, &held(store)?, &[]);
    let here = folders.iter().filter(|it| it.writer == *store.id());
    let here: HashMap<&str, Vec<&FolderObservation>> = here
        .map(|it| (it.folder.as_str(), it.looks.iter().collect()))
        .collect();

    // The same few for every row.
    let mut names: HashMap<String, Option<AccountId>> = HashMap::new();
    let mut of_folder: HashMap<String, Vec<(UtcMs, ProjectId)>> = HashMap::new();
    let (mut whose, mut map) = (Whose::default(), Map::new());
    samples(old, i64::MIN, store.id(), |sample| {
        let Ok(made) = sample.made else {
            return Ok(true);
        };
        let request = made.request;
        let there = sample.account.and_then(|name| {
            let id = names
                .entry(name)
                .or_insert_with_key(|name| mac::account(name));
            id.clone()
        });
        match (there.as_ref(), owners.account_of(&request)) {
            (there, here) if there == here => whose.same += 1,
            (Some(_), Some(_)) => whose.another += 1,
            (Some(_), None) => whose.nobody_here += 1,
            (None, _) => whose.nobody_there += 1,
        }

        let project = project(&request, &mut of_folder, |folder| {
            let looks = here.get(folder).map_or(&[][..], Vec::as_slice);
            rules.projects(store.id(), folder, looks)
        });
        let landed = project.map(|project| projects.shown_as(&project).clone());
        let of = map.entry(sample.project.unwrap_or_default()).or_default();
        *of.entry(landed).or_default() += 1;
        Ok(true)
    })?;
    Ok((whose, map))
}

fn project(
    request: &Request,
    known: &mut HashMap<String, Vec<(UtcMs, ProjectId)>>,
    projects: impl Fn(&str) -> Vec<(UtcMs, ProjectId)>,
) -> Landed {
    let folder = request.folder.as_ref()?;
    if !known.contains_key(folder) {
        known.insert(folder.clone(), projects(folder));
    }
    let all = known.get(folder)?;
    let begun = all.partition_point(|(from, _)| *from <= request.at);
    Some(all[begun.checked_sub(1)?].1.clone())
}

/// Every project that there is work in here, looked at or not.
fn held(store: &dyn Store) -> Result<Vec<ProjectId>> {
    let query = UsageQuery {
        filter: Filter::default(),
        span: None,
        grain: Grain::Whole,
        zone: pacer_domain::Zone::utc(),
        by: vec![Dim::Project],
    };
    let rows = store.usage(&query)?.value.into_iter();
    Ok(rows
        .filter_map(|row| row.by.into_iter().next()?)
        .map(ProjectId::new)
        .collect())
}
