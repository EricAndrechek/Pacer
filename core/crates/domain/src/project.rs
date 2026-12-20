//! Which project a folder belongs to, worked out from what was seen of every
//! folder. Nothing here is ever stored: a better rule, a repository that was
//! renamed or a merge taken back changes the answers and no fact.
//!
//! Two steps. [`projects_of`] names the projects of one folder from looks at that
//! folder alone, and a store counts by those names. [`Projects`] then finds the
//! names that are one project and folds them together, over the answers.
//!
//! A name is `git:<host>/<path>`, the same on every machine, or
//! `folder:<writer>:<path>` for a folder on one machine. What a folder happens
//! to be called never makes two projects one.

mod choice;
mod groups;
mod inside;
mod name;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::fact::spelled;
use crate::{FolderObservation, FolderState, ProjectId, UtcMs, WriterId};

pub use choice::{ProjectChoice, ProjectPair};
use groups::Groups;
pub use inside::Inside;

/// Raised with every change to what [`projects_of`] answers, so that a store
/// knows its totals by project are out of date.
pub const PROJECT_RULES: u64 = 3;

/// The projects of one folder, from looks at that folder in any order, each with the
/// time from which on the folder was that. The first one goes back to the beginning of
/// time, so there is always one, and with no look at all the folder's path has to do.
///
/// A folder has one project for as long as one repository is in it, whatever becomes of
/// its address: a repository that is renamed takes its history along. Another repository
/// put in the same place begins its own.
pub fn projects_of(
    writer: &WriterId,
    folder: &str,
    looks: &[&FolderObservation],
) -> Vec<(UtcMs, ProjectId)> {
    // What stands around it since it is gone says less than what it was.
    let looks = in_time(looks);
    if name::is_of_an_agent(folder, looks.iter().any(|it| is_here(it))) {
        return vec![(UtcMs(i64::MIN), name::of_agents(writer))];
    }
    let seen: Vec<_> = looks.iter().copied().filter(|it| was_there(it)).collect();
    let (looks, path) = if seen.is_empty() {
        (looks, name::outside_worktrees(folder))
    } else {
        (seen, folder)
    };
    let mut projects: Vec<(UtcMs, ProjectId)> = Vec::new();
    for (from, looks) in stays(&looks) {
        let project = repository_at(looks).unwrap_or_else(|| name::in_folder(writer, path));
        if projects.last().is_some_and(|(at, _)| *at == from) {
            projects.pop(); // two looks at one moment: the second is the later
        }
        if projects.last().is_none_or(|(_, last)| *last != project) {
            projects.push((from, project));
        }
    }
    projects
}

/// The looks, the oldest first, cut where another repository was found, and when each
/// part began. Looks that found no repository belong to what was there before: whoever
/// begins one with `git init` does not begin another project.
fn stays<'l, 'a>(looks: &'l [&'a FolderObservation]) -> Vec<(UtcMs, &'l [&'a FolderObservation])> {
    let (mut stays, mut from, mut begin) = (Vec::new(), UtcMs(i64::MIN), 0);
    let mut last: Option<&FolderObservation> = None;
    for (index, look) in looks.iter().enumerate() {
        if look.repository.is_none() {
            continue;
        }
        if last.is_some_and(|last| is_another(last, look)) {
            stays.push((from, &looks[begin..index]));
            // Looks come after the work that led to them, so what was done since it was
            // made is its own. One that was moved here is older than it was here.
            let before = looks[index - 1].at;
            let since = |made: &UtcMs| before < *made && *made <= look.at;
            from = made(look).filter(since).unwrap_or(look.at);
            begin = index;
        }
        last = Some(look);
    }
    stays.push((from, &looks[begin..]));
    stays
}

/// The projects as they are shown: names that are one project folded together,
/// and the pairs that only a person can decide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Projects {
    shown_as: BTreeMap<ProjectId, ProjectId>,
    all: BTreeMap<ProjectId, Project>,
    suggestions: Vec<Suggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Every name that counts towards it, its own included.
    pub names: BTreeSet<ProjectId>,
    /// Seen only in places the system clears by itself.
    pub temporary: bool,
    /// Where it is, in the letters it was written in: `github.com/Acme/App`, or
    /// a folder. For people; compare the names instead.
    pub place: String,
}

/// Two projects that may be one. They stay two until somebody answers with a
/// [`ProjectChoice`], whichever way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub project: ProjectId,
    /// The later of the two, when that is known.
    pub other: ProjectId,
    pub why: Why,
}

/// Its text is the reason, for the person who decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Fork,
    Copied,
    Unchecked,
    SameStart,
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fork => {
                "One folder moved from the first address to the second and still lists the first \
                 as another remote, as a fork does."
            }
            Self::Copied => {
                "Folders that began at the first address went on to different ones, as copies of \
                 a template do."
            }
            Self::Unchecked => {
                "One folder has had both addresses, but there were no first commits to compare: \
                 a renamed repository, or another one in the same place."
            }
            Self::SameStart => {
                "They share a first commit: a fork, a copy, or one repository that was renamed \
                 and cloned again."
            }
        })
    }
}

impl Projects {
    /// `looks` are all there are, at every folder on every machine. `held` are
    /// the projects a store has usage for, which may come from folders nobody
    /// looked at. The order of none of them matters, and repeats change nothing.
    pub fn new(
        looks: &[&FolderObservation],
        held: &[ProjectId],
        choices: &[ProjectChoice],
    ) -> Self {
        // What one of its agents cloned says nothing of the project that all of them are.
        let mut looks = in_time(looks);
        looks.retain(|look| !name::is_of_an_agent(&look.folder, is_here(look)));
        let looks = &looks[..];
        let checkouts = checkouts(looks);
        let moves = moves(&checkouts);
        let copied = copied(&moves);

        let chosen = choices
            .iter()
            .flat_map(|choice| [&choice.pair.project, &choice.pair.other]);
        let names = looks.iter().map(|look| name_at(look));
        let names = names.chain(held.iter().chain(chosen).cloned());
        let mut groups = Groups::new(names);

        // What the person said comes first, the latest first, and stands in the
        // way of everything after it.
        let mut said: Vec<_> = choices.iter().collect();
        said.sort_by(|a, b| b.order().cmp(&a.order()));
        for choice in said {
            let pair = &choice.pair;
            if pair.one {
                groups.fold(&pair.project, &pair.other);
            } else {
                groups.keep_apart(&pair.project, &pair.other);
            }
        }
        fold_places(&checkouts, &mut groups);
        let mut renames: Vec<_> = moves
            .iter()
            .filter(|((from, _), step)| step.is_rename() && !copied.contains(from))
            .collect();
        renames.sort_by(|a, b| (b.1.at, b.0).cmp(&(a.1.at, a.0)));
        for ((from, to), _) in renames {
            groups.fold(from, to);
        }
        join_by_start(&checkouts, &mut groups);

        let shown_as = groups.shown_as(&first_seen(looks));
        let all = described(&shown_as, looks);
        let mut projects = Self {
            shown_as,
            all,
            suggestions: Vec::new(),
        };
        projects.suggestions = projects.suggest(looks, &moves, &copied, &groups);
        projects
    }

    /// The project a name is shown as. One never heard of is its own.
    pub fn shown_as<'a>(&'a self, name: &'a ProjectId) -> &'a ProjectId {
        self.shown_as.get(name).unwrap_or(name)
    }

    pub fn all(&self) -> &BTreeMap<ProjectId, Project> {
        &self.all
    }

    pub fn suggestions(&self) -> &[Suggestion] {
        &self.suggestions
    }

    /// What to call each project: as the folder it is in, or `owner/name` of its address where
    /// `folder` knows none, with as much of what is in front as it takes to tell two apart.
    /// `machine` names a writer, for folders at the same path on two machines.
    pub fn display_names<'p>(
        &'p self,
        folder: impl Fn(&ProjectId) -> Option<&'p str>,
        machine: impl Fn(&str) -> String,
    ) -> BTreeMap<&'p ProjectId, String> {
        name::distinct(&self.all, folder, machine)
    }

    fn suggest(
        &self,
        looks: &[&FolderObservation],
        moves: &Moves,
        copied: &BTreeSet<ProjectId>,
        groups: &Groups,
    ) -> Vec<Suggestion> {
        let mut found: BTreeMap<_, Suggestion> = BTreeMap::new();
        let mut add = |project: &ProjectId, other: &ProjectId, why| {
            let (project, other) = (self.shown_as(project), self.shown_as(other));
            let lasting = |name| self.all.get(name).is_some_and(|it| !it.temporary);
            if groups.are_undecided(project, other) && lasting(project) && lasting(other) {
                let pair = (project.min(other).clone(), project.max(other).clone());
                let (project, other) = (project.clone(), other.clone());
                let suggestion = Suggestion {
                    project,
                    other,
                    why,
                };
                found.entry(pair).or_insert(suggestion);
            }
        };
        for ((from, to), step) in moves {
            if step.kept {
                add(from, to, Why::Fork);
            } else if !step.proven {
                add(from, to, Why::Unchecked);
            } else if copied.contains(from) {
                add(from, to, Why::Copied);
            }
        }
        let mut starts: BTreeMap<&str, BTreeSet<&ProjectId>> = BTreeMap::new();
        for look in looks {
            if let Some(shown) = self.shown_as.get(&name_at(look)) {
                for commit in first_commits(look) {
                    starts.entry(commit).or_default().insert(shown);
                }
            }
        }
        for projects in starts.values() {
            for (index, project) in projects.iter().enumerate() {
                for other in projects.iter().skip(index + 1) {
                    add(project, other, Why::SameStart);
                }
            }
        }
        found.into_values().collect()
    }
}

/// One repository on one machine, its worktrees included, as it was seen: the
/// oldest look first.
type Checkout<'a> = Vec<&'a FolderObservation>;

fn checkouts<'a>(looks: &[&'a FolderObservation]) -> Vec<Checkout<'a>> {
    let mut checkouts: BTreeMap<(&WriterId, &str), Checkout> = BTreeMap::new();
    for look in looks {
        if let Some(repository) = &look.repository {
            let main = (&look.writer, repository.main.as_str());
            checkouts.entry(main).or_default().push(look);
        }
    }
    checkouts.into_values().collect()
}

/// What is known about a checkout's address changing from one to another.
struct Move {
    at: UtcMs,
    /// It was one repository all along, or both looks found the same first commit.
    proven: bool,
    /// The old address stayed, as another remote.
    kept: bool,
}

impl Move {
    /// A renamed repository's old address is no use to anyone, so one that is
    /// still listed belongs to another repository.
    fn is_rename(&self) -> bool {
        self.proven && !self.kept
    }
}

type Moves = BTreeMap<(ProjectId, ProjectId), Move>;

/// Every change of address. Only between addresses another machine could reach:
/// a clone of a folder on this disk was copied from it, not renamed.
fn moves(checkouts: &[Checkout]) -> Moves {
    let mut moves = Moves::new();
    for looks in checkouts {
        for pair in spells(looks).windows(2) {
            let [before, after] = pair else { continue };
            let known = !before.commits.is_empty() && !after.commits.is_empty();
            let share = !before.commits.is_disjoint(&after.commits);
            let one = is_one(before.last, after.first);
            let is_another = if share { one == Some(false) } else { known };
            if is_another && one != Some(true) {
                continue; // another repository, put in the same place
            }
            let proven = one == Some(true) || share;
            let remotes = after.first.repository.iter().flat_map(|it| &it.remotes);
            let mut remotes =
                remotes.filter_map(|it| name::at_address(&after.first.writer, &it.address));
            let step = Move {
                at: after.first.at,
                proven,
                kept: remotes.any(|remote| remote == before.address),
            };
            moves
                .entry((before.address.clone(), after.address.clone()))
                .and_modify(|known| {
                    known.at = known.at.max(step.at);
                    known.proven |= step.proven;
                    known.kept |= step.kept;
                })
                .or_insert(step);
        }
    }
    moves
}

/// The time a checkout had one address.
struct Spell<'a> {
    address: ProjectId,
    first: &'a FolderObservation,
    last: &'a FolderObservation,
    /// Of every look in that time: a worktree can be on a branch that began
    /// with a commit of its own.
    commits: BTreeSet<&'a str>,
}

fn spells<'a>(looks: &Checkout<'a>) -> Vec<Spell<'a>> {
    let mut spells: Vec<Spell> = Vec::new();
    for look in looks.iter().copied() {
        let Some(address) = address_at(look).filter(ProjectId::is_address) else {
            continue;
        };
        if spells.last().is_none_or(|last| last.address != address) {
            spells.push(Spell {
                address,
                first: look,
                last: look,
                commits: BTreeSet::new(),
            });
        }
        if let Some(last) = spells.last_mut() {
            last.last = look;
            last.commits
                .extend(first_commits(look).iter().map(String::as_str));
        }
    }
    spells
}

/// Addresses that became different ones. A repository is renamed to one address,
/// so what became several was copied, and the copies have nothing to do with
/// each other. Unless they meet again: then it was renamed more than once, and
/// some checkouts saw less of it than others.
fn copied(moves: &Moves) -> BTreeSet<ProjectId> {
    let mut next: BTreeMap<&ProjectId, BTreeSet<&ProjectId>> = BTreeMap::new();
    for ((from, to), step) in moves {
        if step.is_rename() {
            next.entry(from).or_default().insert(to);
        }
    }
    let leads_to = |first, without| {
        let mut reached = BTreeSet::from([first]);
        let mut open = vec![first];
        while let Some(address) = open.pop() {
            for to in next.get(address).into_iter().flatten().copied() {
                if to != without && reached.insert(to) {
                    open.push(to);
                }
            }
        }
        reached
    };
    let mut copied = BTreeSet::new();
    for (from, all) in &next {
        let ends = all.iter().map(|to| leads_to(*to, *from));
        let met = ends.reduce(|a, b| &a & &b).unwrap_or_default();
        if met.is_empty() {
            copied.insert((*from).clone());
        }
    }
    copied
}

/// A name made from the path of a known checkout, or of a folder that was seen
/// in it, is that checkout's project. A folder found gone was not: a repository
/// of its own may have been there.
fn fold_places(checkouts: &[Checkout], groups: &mut Groups) {
    let mut places: BTreeMap<ProjectId, (UtcMs, ProjectId)> = BTreeMap::new();
    for looks in checkouts {
        let Some(project) = repository_at(looks) else {
            continue;
        };
        // One that had no address goes by its path, and keeps that name when another
        // one is put in its place.
        let last = looks.last().copied();
        let replaced =
            |look: &&&FolderObservation| last.is_some_and(|last| is_one(look, last) == Some(false));
        let kept: BTreeSet<_> = looks
            .iter()
            .filter(replaced)
            .map(|it| name_at(it))
            .collect();
        for look in looks {
            let checkout = look.repository.iter().flat_map(|it| [&it.main, &it.top]);
            for path in checkout.chain(was_there(look).then_some(&look.folder)) {
                let name = name::in_folder(&look.writer, path);
                if kept.contains(&name) {
                    continue;
                }
                let here = (look.at, project.clone());
                let place = places.entry(name).or_insert_with(|| here.clone());
                // What was there last, if two repositories took turns.
                *place = here.max(place.clone());
            }
        }
    }
    for (folder, (_, project)) in places {
        // The person's word about a folder is about what was there then, not
        // about a repository put in its place later.
        if !groups.is_folded(&folder) {
            groups.fold(&folder, &project);
        }
    }
}

/// Checkouts that never had an address are one repository when they share a
/// first commit: nothing better exists to go by, and nothing speaks against it.
/// If one of them was given an address since, the others follow, unless two were
/// given different ones.
fn join_by_start(checkouts: &[Checkout], groups: &mut Groups) {
    let mut starts: BTreeMap<&str, BTreeSet<ProjectId>> = BTreeMap::new();
    for look in checkouts.iter().flatten() {
        if address_at(look).is_none() {
            for commit in first_commits(look) {
                starts.entry(commit).or_default().insert(name_at(look));
            }
        }
    }
    for names in starts.values() {
        let with: Vec<_> = names.iter().filter(|it| groups.has_address(it)).collect();
        let mut one: Vec<_> = names.iter().filter(|it| !groups.has_address(it)).collect();
        if with.windows(2).all(|pair| groups.are_one(pair[0], pair[1])) {
            one.extend(with);
        }
        for pair in one.windows(2) {
            groups.join(pair[0], pair[1]);
        }
    }
}

fn first_seen(looks: &[&FolderObservation]) -> BTreeMap<ProjectId, UtcMs> {
    let mut first = BTreeMap::new();
    for look in looks {
        let at = first.entry(name_at(look)).or_insert(look.at);
        *at = look.at.min(*at);
    }
    first
}

fn described(
    shown_as: &BTreeMap<ProjectId, ProjectId>,
    looks: &[&FolderObservation],
) -> BTreeMap<ProjectId, Project> {
    let mut all: BTreeMap<ProjectId, Project> = BTreeMap::new();
    for (name, shown) in shown_as {
        let project = all.entry(shown.clone()).or_insert_with(|| Project {
            names: BTreeSet::new(),
            temporary: false,
            place: name::place(shown).to_owned(),
        });
        project.names.insert(name.clone());
    }
    let mut seen: BTreeMap<&ProjectId, bool> = BTreeMap::new();
    for look in looks {
        let name = name_at(look);
        let Some(shown) = shown_as.get(&name) else {
            continue;
        };
        *seen.entry(shown).or_insert(true) &= look.temporary;
        if let (Some(project), Some(remote)) = (all.get_mut(shown), main_remote(look))
            && name == *shown
            && shown.is_address()
        {
            // In time order, so the latest spelling stays.
            project.place = remote.address.to_string();
        }
    }
    for (shown, temporary) in seen {
        if let Some(project) = all.get_mut(shown) {
            project.temporary = temporary;
        }
    }
    all
}

/// What the repository at one place is called, from looks at that place alone,
/// the oldest first: by the last address it had. A repository whose address was taken away keeps
/// it; another repository put in the same place does not inherit it.
fn repository_at(looks: &[&FolderObservation]) -> Option<ProjectId> {
    let mut latest = looks.iter().rev().filter(|it| it.repository.is_some());
    let last = latest.next()?;
    let same = std::iter::once(last).chain(latest.filter(|look| !is_another(look, last)));
    let mut addresses = same.filter_map(|look| address_at(look));
    Some(addresses.next().unwrap_or_else(|| name_at(last)))
}

fn was_there(look: &FolderObservation) -> bool {
    look.state != FolderState::Gone
}

/// Whether it is, or was, a place on that computer at all.
fn is_here(look: &FolderObservation) -> bool {
    was_there(look) || look.repository.is_some()
}

/// What one look alone says.
fn name_at(look: &FolderObservation) -> ProjectId {
    let path = match (&look.repository, &look.state) {
        (Some(repository), _) => &repository.main,
        (None, FolderState::Gone) => name::outside_worktrees(&look.folder),
        (None, _) => &look.folder,
    };
    address_at(look).unwrap_or_else(|| name::in_folder(&look.writer, path))
}

fn address_at(look: &FolderObservation) -> Option<ProjectId> {
    name::at_address(&look.writer, &main_remote(look)?.address)
}

/// The remote a repository goes by. Git calls it `origin` unless told otherwise;
/// where nothing has that name, any choice will do if it is always the same.
///
/// An `origin` whose address says nothing leaves the repository without one.
/// Another remote is often the repository it was forked from.
fn main_remote(look: &FolderObservation) -> Option<&crate::Remote> {
    let remotes = &look.repository.as_ref()?.remotes;
    let says = |remote: &&crate::Remote| {
        remote.name == "origin" || name::at_address(&look.writer, &remote.address).is_some()
    };
    remotes
        .iter()
        .filter(says)
        .min_by_key(|remote| (remote.name != "origin", &remote.name, &remote.address))
}

fn first_commits(look: &FolderObservation) -> &[String] {
    match &look.repository {
        Some(repository) => &repository.first_commits,
        None => &[],
    }
}

fn share_a_start(a: &FolderObservation, b: &FolderObservation) -> bool {
    let theirs = first_commits(b);
    first_commits(a).iter().any(|it| theirs.contains(it))
}

fn made(look: &FolderObservation) -> Option<UtcMs> {
    look.repository.as_ref()?.made
}

/// Whether two looks at one place found the same repository, if they can tell: one that
/// was cloned again is not the same.
fn is_one(a: &FolderObservation, b: &FolderObservation) -> Option<bool> {
    Some(made(a)? == made(b)?)
}

/// Certainly two repositories. Where it is not known when they were made: the first
/// commits of both are known, and none is the same.
fn is_another(a: &FolderObservation, b: &FolderObservation) -> bool {
    let known = !first_commits(a).is_empty() && !first_commits(b).is_empty();
    is_one(a, b).map_or_else(|| known && !share_a_start(a, b), |one| !one)
}

/// Oldest first, the same order whatever order they came in.
fn in_time<'a>(looks: &[&'a FolderObservation]) -> Vec<&'a FolderObservation> {
    let mut looks = looks.to_vec();
    looks.sort_by(|a, b| {
        let place = |look: &'a FolderObservation| (look.at, &look.writer, &look.folder);
        // Two copies of one look, which a store would have made one.
        let copies = || spelled(*a).cmp(&spelled(*b));
        place(a).cmp(&place(b)).then_with(copies)
    });
    looks
}

#[cfg(test)]
mod tests;
