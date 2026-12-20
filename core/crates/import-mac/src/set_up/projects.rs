//! Projects that were one in the app and are several here, and what somebody said of one.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::settings::{COLOR_SEED, SettingName, SettingValue};
use pacer_domain::{Extras, ProjectChoice, ProjectId, ProjectPair, UtcMs};
use serde_json::json;

use super::{Left, NO_TIME, Wish, Wishes};
use crate::error::Result;
use crate::old::{ALIASES, BUDGETS, COLORS, FOLDERS, OldStore, filled, int, real, time};
use crate::projects::{Here, Work, work};

/// The app's projects, each by the folder it is named after, in the names of this store.
pub struct Projects<'a, 'h> {
    here: &'a mut Here<'h>,
    work: Work,
}

impl<'a, 'h> Projects<'a, 'h> {
    pub fn new(old: &OldStore, here: &'a mut Here<'h>) -> Result<Self> {
        let work = work(old, here)?;
        Ok(Self { here, work })
    }

    /// What the app's project in `folder` is here: more than one only where that has to stay.
    pub fn of(&self, folder: &str) -> BTreeSet<ProjectId> {
        let names = self.work.get(folder).into_iter().flat_map(BTreeMap::keys);
        let shown: BTreeSet<_> = names.map(|name| self.shown(name)).collect();
        match shown.is_empty() {
            true => self.here.now(folder).into_iter().collect(),
            false => shown,
        }
    }

    fn shown(&self, name: &ProjectId) -> ProjectId {
        self.here.projects.shown_as(name).clone()
    }

    /// Has each of the app's projects be one here, where this core does not come to that by
    /// itself. Two that the app had stay two, unless they are one here already.
    pub fn join(&mut self, old: &OldStore, wishes: &mut Wishes) -> Result<()> {
        let aliases = Aliases::read(old)?;
        self.take_apart(old, &aliases, wishes)?;

        // What somebody joined by hand is theirs, also when there was no work in it.
        let mut theirs = self.work.clone();
        for (folder, _) in aliases.0.iter().filter(|(_, alias)| alias.by_hand) {
            let project = aliases.end(folder);
            if let Some((_, name)) = self.here.names(folder).pop() {
                let of = theirs.entry(project.to_owned()).or_default();
                of.entry(name).or_default();
            }
        }

        let mut has: BTreeMap<&str, BTreeMap<ProjectId, u64>> = BTreeMap::new();
        let mut whose: BTreeMap<ProjectId, BTreeSet<&str>> = BTreeMap::new();
        for (project, names) in &theirs {
            for (name, requests) in names {
                let shown = self.shown(name);
                whose.entry(shown.clone()).or_default().insert(project);
                *has.entry(project).or_default().entry(shown).or_default() += requests;
            }
        }
        let mut pairs = vec![];
        for (project, has) in &has {
            let is_only_theirs = |id: &ProjectId| {
                let whose = whose.get(id);
                whose.is_none_or(|whose| whose.iter().all(|it| it == project))
            };
            // What its folder is today is where its next work goes, and it keeps its name.
            let today = self.here.now(project);
            let today = today.filter(|id| has.contains_key(id) || is_only_theirs(id));
            let most = || {
                let most = has.iter().max_by_key(|(_, requests)| **requests);
                most.map(|(id, _)| id.clone())
            };
            let Some(other) = today.or_else(most) else {
                continue;
            };
            let mut is_in_anothers = false;
            for part in has.keys().filter(|part| **part != other) {
                // What agents did belongs to no folder, however it came to be counted for one.
                if is_only_theirs(part) && !part.is_of_agents() && !other.is_of_agents() {
                    pairs.push(pair(part.clone(), other.clone(), true));
                } else {
                    is_in_anothers = true;
                }
            }
            if is_in_anothers {
                wishes.leave(Left::InAnothers, Some((*project).to_owned()));
            }
        }
        self.say(pairs, wishes);
        Ok(())
    }

    /// Two of one repository that somebody did not want to be one.
    fn take_apart(&mut self, old: &OldStore, aliases: &Aliases, wishes: &mut Wishes) -> Result<()> {
        struct Found {
            folder: String,
            address: String,
            is_top: bool,
            is_apart: bool,
        }
        let columns = ["ZPATH", "ZGITROOT", "ZORIGINURL", "ZAUTOMERGEREJECTED"];
        let found = old.rows(&FOLDERS, &columns, |row| {
            let (folder, top, address) = (filled(row, 0)?, filled(row, 1)?, filled(row, 2)?);
            let is_top = folder == top;
            let is_apart = int(row, 3)? == Some(1);
            Ok(folder.zip(address).map(|(folder, address)| Found {
                folder,
                address,
                is_top,
                is_apart,
            }))
        })?;
        let found: Vec<_> = found.into_iter().flatten().collect();
        let mut pairs = vec![];
        for one in found.iter().filter(|it| it.is_apart) {
            let others = found.iter().filter(|it| {
                it.is_top
                    && it.address == one.address
                    && aliases.end(&it.folder) != aliases.end(&one.folder)
            });
            let mut has_one_name = false;
            for other in others {
                let name = |folder: &str| self.here.names(folder).pop().map(|(_, name)| name);
                let (Some(a), Some(b)) = (name(&one.folder), name(&other.folder)) else {
                    continue;
                };
                if a == b {
                    has_one_name = true;
                } else if self.shown(&a) == self.shown(&b) {
                    pairs.push(pair(a, b, false));
                }
            }
            if has_one_name {
                wishes.leave(Left::OneRepository, Some(one.folder.clone()));
            }
        }
        self.say(pairs, wishes);
        Ok(())
    }

    /// Those that hold. Where somebody said of this very pair or of others what goes against
    /// one, that counts, and to store it would only be confusing.
    fn say(&mut self, pairs: Vec<ProjectChoice>, wishes: &mut Wishes) {
        if pairs.is_empty() {
            return;
        }
        self.here.count_as_one(pairs.clone());
        for ProjectChoice { pair, at } in pairs {
            let are_one = self.shown(&pair.project) == self.shown(&pair.other);
            if are_one == pair.one {
                wishes.add(Wish::new(pair.name(), pair.value(), at));
            }
        }
    }

    /// What somebody chose for a project, and what the app made its colour of where nobody did.
    pub fn colors(&self, old: &OldStore, wishes: &mut Wishes) -> Result<()> {
        let columns = ["ZPROJECTPATH", "ZCOLORHEX", "ZCOLORSEED", "ZUPDATEDAT"];
        let rows = old.rows(&COLORS, &columns, |row| {
            let said = (filled(row, 1)?, filled(row, 2)?);
            Ok((filled(row, 0)?, said, time(row, 3)?))
        })?;
        let mut seeds: BTreeMap<ProjectId, (u64, String)> = BTreeMap::new();
        for (folder, (hex, its_seed), at) in rows {
            let Some(folder) = folder else {
                continue;
            };
            if let Some(hex) = hex {
                let value = json!({"hex": color(&hex)});
                self.of_each(&folder, SettingName::ProjectColor, &value, at, wishes);
            }
            let seed = seed(its_seed.as_ref().unwrap_or(&folder));
            for (project, requests) in self.done_in(&folder) {
                // Of several that are one here, the one with most of its work is what
                // somebody knows it by.
                let this = (requests, seed.clone());
                let most = seeds.entry(project).or_insert_with(|| this.clone());
                *most = this.max(most.clone());
            }
        }
        for (project, (_, seed)) in seeds {
            let name = SettingName::ProjectColor(project.clone());
            if let Some(wish) = wishes.all.get_mut(&name) {
                wish.value[COLOR_SEED] = seed.into();
            } else {
                // Nobody said it, so it has no time.
                let value = json!({COLOR_SEED: seed});
                wishes.add(self.wish(project, SettingName::ProjectColor, value, NO_TIME));
            }
        }
        Ok(())
    }

    /// How many requests of the app's project in `folder` are in each project here.
    fn done_in(&self, folder: &str) -> BTreeMap<ProjectId, u64> {
        let mut done = BTreeMap::new();
        for (name, requests) in self.work.get(folder).into_iter().flatten() {
            *done.entry(self.shown(name)).or_default() += requests;
        }
        done
    }

    pub fn budgets(&self, old: &OldStore, wishes: &mut Wishes) -> Result<()> {
        let columns = [
            "ZPROJECTPATH",
            "ZDAILYLIMITUSD",
            "ZWEEKLYLIMITUSD",
            "ZENABLED",
            "ZUPDATEDAT",
        ];
        let rows = old.rows(&BUDGETS, &columns, |row| {
            let usd = (real(row, 1)?, real(row, 2)?);
            Ok((filled(row, 0)?, usd, int(row, 3)?, time(row, 4)?))
        })?;
        for (folder, (day, week), on, at) in rows {
            // Somebody opened the form and typed nothing.
            if let (Some(folder), true) = (folder, day.or(week).is_some()) {
                let value = json!({"day_usd": day, "week_usd": week, "on": on != Some(0)});
                self.of_each(&folder, SettingName::ProjectBudget, &value, at, wishes);
            }
        }
        Ok(())
    }

    /// Says it of what the app's project in `folder` is here.
    fn of_each(
        &self,
        folder: &str,
        name: fn(ProjectId) -> SettingName,
        value: &serde_json::Value,
        at: Option<UtcMs>,
        wishes: &mut Wishes,
    ) {
        for project in self.of(folder) {
            let at = at.unwrap_or(NO_TIME);
            wishes.add(self.wish(project, name, value.clone(), at));
        }
    }

    fn wish(
        &self,
        project: ProjectId,
        name: fn(ProjectId) -> SettingName,
        value: serde_json::Value,
        at: UtcMs,
    ) -> Wish {
        let all = self.here.projects.all().get(&project);
        let also = all.into_iter().flat_map(|it| &it.names).cloned();
        Wish {
            also: also.map(name).collect(),
            ..Wish::new(name(project), value, at)
        }
    }
}

/// `#2f80ed`, also where the app wrote it without the first letter.
pub fn color(hex: &str) -> String {
    format!("#{}", hex.trim_start_matches('#'))
}

/// What the app made a colour of, as it stands in the setting: `pacerFNV1a` of the app's
/// `PacerUI/CollectionColor.swift`, 64-bit FNV-1a over the bytes and then the last steps of
/// MurmurHash3, in 16 hexadecimal digits. Only that: the text can be an address or a path, and
/// a colour says neither.
pub fn seed(of: &str) -> String {
    let hash = of.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let hash = (hash ^ hash >> 33).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let hash = (hash ^ hash >> 33).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    format!("{:016x}", hash ^ hash >> 33)
}

/// Never with a time of the app's: the latest word about any pair is heard first, and what
/// somebody said here of others can go against this one.
fn pair(project: ProjectId, other: ProjectId, one: bool) -> ProjectChoice {
    let pair = ProjectPair {
        project,
        other,
        one,
        extras: Extras::default(),
    };
    ProjectChoice { pair, at: NO_TIME }
}

/// Folders whose work the app counts for another one.
struct Aliases(BTreeMap<String, Alias>);

struct Alias {
    target: String,
    /// Otherwise the app found it out, as this core does too.
    by_hand: bool,
}

impl Aliases {
    fn read(old: &OldStore) -> Result<Self> {
        let columns = ["ZSOURCEPATH", "ZCANONICALPATH", "ZISAUTOGENERATED"];
        let rows = old.rows(&ALIASES, &columns, |row| {
            let by_hand = int(row, 2)? != Some(1);
            let target = filled(row, 1)?;
            let alias = target.map(|target| Alias { target, by_hand });
            Ok(filled(row, 0)?.zip(alias))
        })?;
        Ok(Self(rows.into_iter().flatten().collect()))
    }

    /// The project that work in `folder` is counted for: the app follows one alias after the
    /// other, and stays where that goes in a circle.
    fn end<'f>(&'f self, folder: &'f str) -> &'f str {
        let mut passed = BTreeSet::from([folder]);
        let mut end = folder;
        while let Some(alias) = self.0.get(end) {
            if !passed.insert(&alias.target) {
                break;
            }
            end = &alias.target;
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use super::seed;

    /// What `pacerFNV1a` itself gives for them, run by itself.
    #[test]
    fn a_seed_is_what_the_app_made_of_it() {
        for (text, expected) in [
            ("", "efd01f60ba992926"),
            ("app", "f86888009b0399d1"),
            ("/work/globex/site", "35696ad4aec4476d"),
            ("git.example.com/acme/app", "72c143289fc32020"),
            ("/w/caf\u{e9}", "b5a9dbd86c6b3255"),
        ] {
            assert_eq!(seed(text), expected, "{text}");
        }
    }
}
