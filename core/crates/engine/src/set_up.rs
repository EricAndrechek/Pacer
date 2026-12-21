//! What people set up (`core/docs/settings.md`), as it stands on this computer, and what it
//! comes to: which colour a project has, which projects are in a collection, how much of a
//! budget was spent.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::settings::{
    Collection, CollectionFolders, ProjectBudget, ProjectColor, SettingName, SettingValue,
};
use pacer_domain::{Day, NanoUsd, ProjectChoice, ProjectId, SettingChange, SlotSpan, UtcMs, Zone};
use pacer_ports::{Bucket, Dim, Filter, Grain, Store, StoreResult, UsageQuery};
use serde_json::Value;

use crate::KnownProjects;

/// Every setting of projects and collections that holds here.
#[derive(Debug, Default)]
pub struct SetUp {
    colors: BTreeMap<ProjectId, Said<ProjectColor>>,
    budgets: BTreeMap<ProjectId, Said<ProjectBudget>>,
    collections: BTreeMap<String, Collection>,
    folders: BTreeMap<String, CollectionFolders>,
}

/// What was said last, which can be that it is taken back.
#[derive(Debug)]
struct Said<T> {
    at: UtcMs,
    value: Option<T>,
}

/// A collection, and what is in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub id: String,
    pub is: Collection,
    /// Those of this computer.
    pub folders: Vec<String>,
    /// By the names they are shown as.
    pub projects: BTreeSet<ProjectId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetUse {
    /// By the name it is shown as.
    pub project: ProjectId,
    pub budget: ProjectBudget,
    pub today: NanoUsd,
    /// Today and the six days before.
    pub week: NanoUsd,
}

/// The settings that hold here, each with its name. Those of other computers and those that
/// have no name in this version are left out.
pub fn settings_here(store: &dyn Store) -> StoreResult<Vec<(SettingName, SettingChange)>> {
    let all = store.settings()?.value.into_iter();
    let named = all.filter_map(|change| Some((SettingName::read(&change.key)?, change)));
    Ok(named
        .filter(|(name, change)| change.scope == name.scope(store.id()))
        .collect())
}

/// What holds here of one setting. `None` where nothing was said and no rule is the same for
/// everybody.
pub fn holds(store: &dyn Store, name: &SettingName) -> StoreResult<Option<Value>> {
    let said = store.setting(&name.key(), &name.scope(store.id()))?;
    let said = said.and_then(|change| change.value);
    Ok(name.holding(said.as_ref()))
}

/// What was said about pairs of projects.
pub fn choices(store: &dyn Store) -> StoreResult<Vec<ProjectChoice>> {
    let all = settings_here(store)?;
    Ok(all
        .iter()
        .filter_map(|(_, change)| ProjectChoice::read(change))
        .collect())
}

impl<T: SettingValue> Said<T> {
    /// `None` when nobody here can use the value: that counts as if nothing was said.
    fn read(change: &SettingChange) -> Option<Self> {
        let value = change.value.as_ref().map(T::read).transpose().ok()?;
        Some(Self {
            at: change.at,
            value,
        })
    }

    /// What holds for a project with several names: what was said of the one it is shown as,
    /// or else what was said last of any other.
    fn of<'a>(
        said: &'a BTreeMap<ProjectId, Self>,
        known: &KnownProjects,
        project: &ProjectId,
    ) -> Option<&'a T> {
        let others = || {
            let names = known.names_of(project);
            let said = names.iter().filter_map(|name| said.get(name));
            said.max_by_key(|said| said.at)
        };
        said.get(project).or_else(others)?.value.as_ref()
    }
}

impl SetUp {
    pub fn read(store: &dyn Store) -> StoreResult<Self> {
        let mut all = Self::default();
        for (name, change) in settings_here(store)? {
            match name {
                SettingName::ProjectColor(project) => {
                    let said = Said::read(&change);
                    all.colors.extend(said.map(|said| (project, said)));
                }
                SettingName::ProjectBudget(project) => {
                    let said = Said::read(&change);
                    all.budgets.extend(said.map(|said| (project, said)));
                }
                SettingName::Collection(id) => {
                    let value = Said::read(&change).and_then(|said| said.value);
                    all.collections.extend(value.map(|value| (id, value)));
                }
                SettingName::CollectionFolders(id) => {
                    let value = Said::read(&change).and_then(|said| said.value);
                    all.folders.extend(value.map(|value| (id, value)));
                }
                _ => {}
            }
        }
        Ok(all)
    }

    /// What somebody chose. `project` is the name one is shown as.
    pub fn color(&self, known: &KnownProjects, project: &ProjectId) -> Option<&str> {
        let own = self.colors.get(project);
        let seed = own.filter(|own| own.value.as_ref().is_some_and(|it| it.hex.is_none()));
        let Some(seed) = seed else {
            return Said::of(&self.colors, known, project)?.hex.as_deref();
        };
        // It has only a seed. That an import wrote, long before anybody said anything, or it
        // is what is left since somebody took back what was chosen.
        let names = known.names_of(project);
        let others = names.iter().filter_map(|name| self.colors.get(name));
        let last = others.max_by_key(|said| said.at)?;
        let last = last.value.as_ref().filter(|_| last.at > seed.at)?;
        last.hex.as_deref()
    }

    /// What the app made its colour of before anybody chose one: of the name that it is shown
    /// as, or else of another one that it had.
    pub fn color_seed(&self, known: &KnownProjects, project: &ProjectId) -> Option<&str> {
        let seed = |name| {
            let said = self.colors.get(name)?;
            Some((said.at, said.value.as_ref()?.seed.as_deref()?))
        };
        let names = known.names_of(project);
        let others = || names.iter().filter_map(seed).max();
        seed(project).or_else(others).map(|(_, seed)| seed)
    }

    /// Every project with a budget, and what it has used of that.
    pub fn budgets(
        &self,
        store: &dyn Store,
        known: &KnownProjects,
        zone: &Zone,
        today: Day,
    ) -> StoreResult<Vec<BudgetUse>> {
        let projects = self.budgets.keys();
        let projects: BTreeSet<_> = projects.map(|name| known.projects.shown_as(name)).collect();
        let budgets = projects.into_iter().filter_map(|project| {
            let budget = Said::of(&self.budgets, known, project)?;
            Some(BudgetUse {
                project: project.clone(),
                budget: budget.clone(),
                today: NanoUsd(0),
                week: NanoUsd(0),
            })
        });
        let mut budgets: Vec<_> = budgets.collect();
        if budgets.is_empty() {
            return Ok(budgets);
        }
        let names = budgets
            .iter()
            .flat_map(|it| known.names_of(&it.project))
            .collect();
        let used = store.usage(&UsageQuery {
            filter: Filter {
                projects: Some(names),
                ..Filter::default()
            },
            span: Some(SlotSpan {
                from: zone.slots_of(Day(today.0 - 6)).from,
                to: zone.slots_of(today).to,
            }),
            grain: Grain::Day,
            zone: zone.clone(),
            by: vec![Dim::Project],
            folded: known.folded(),
        })?;
        for mut row in used.value {
            let project = row.by.pop().flatten();
            let its = |it: &&mut BudgetUse| project.as_deref() == Some(it.project.as_str());
            if let Some(budget) = budgets.iter_mut().find(its) {
                let cost = row.usage.cost.all().0;
                budget.week.0 += cost;
                if row.bucket == Bucket::Day(today) {
                    budget.today.0 += cost;
                }
            }
        }
        Ok(budgets)
    }

    /// Every collection, as they are listed.
    pub fn collections(&self, known: &KnownProjects) -> Vec<Held> {
        let shown = |projects: &[ProjectId]| -> BTreeSet<ProjectId> {
            let projects = projects.iter().map(|id| known.projects.shown_as(id));
            projects.cloned().collect()
        };
        let mut except = BTreeMap::new();
        let mut all = BTreeMap::new();
        for (id, collection) in &self.collections {
            let folders = self.folders.get(id);
            let folders = folders.map_or(vec![], |it| it.folders.clone());
            let not_these = shown(&collection.except);
            let mut projects = shown(&collection.projects);
            projects.extend(known.inside(&folders));
            projects.retain(|project| !not_these.contains(project));
            except.insert(id, not_these);
            let held = Held {
                id: id.clone(),
                is: collection.clone(),
                folders,
                projects,
            };
            all.insert(id, held);
        }
        // What those inside hold is added until nothing comes to any of them any more. So one
        // that is inside itself needs no care: it has all of that already.
        loop {
            let mut has_grown = false;
            for (id, collection) in &self.collections {
                let inside = collection.inside.iter().filter_map(|id| all.get(id));
                let inside = inside.flat_map(|it| it.projects.iter());
                let inside = inside.filter(|project| !except[id].contains(project));
                let inside: Vec<_> = inside.cloned().collect();
                if let Some(held) = all.get_mut(id) {
                    let before = held.projects.len();
                    held.projects.extend(inside);
                    has_grown |= held.projects.len() > before;
                }
            }
            if !has_grown {
                break;
            }
        }
        let mut all: Vec<_> = all.into_values().collect();
        all.sort_by(|a, b| {
            // The largest `order` first: the app gives a new one the largest, and lists the
            // newest first, as the app before this core did.
            let place = |it: &Held| {
                (
                    Reverse(it.is.order),
                    it.is.name.to_lowercase(),
                    it.id.clone(),
                )
            };
            place(a).cmp(&place(b))
        });
        all
    }
}

#[cfg(test)]
mod tests;
