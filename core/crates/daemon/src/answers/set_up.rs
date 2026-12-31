//! What people set up, and what it comes to.

use std::collections::{BTreeMap, BTreeSet};

use pacer_api::{
    AllProjects, Budget, Collection, Collections, MaybeOne, Moment, OneSetting, Pair, Project,
    ProjectIs, SCHEMA_VERSION, Setting, Settings, public_id, usd,
};
use pacer_domain::settings::{ONE_OF_EACH, SettingName};
use pacer_domain::{AccountId, ProjectId, SettingChange};
use pacer_engine::{BudgetUse, SetUp, choices, settings_here};
use pacer_ports::StoreResult;
use serde_json::Value;

use super::{Answers, Whose, subfolders};

/// Where a value names an account: an alert's rule, and a chip of the menu bar.
const ACCOUNT: &str = "account";
const CHIPS: &str = "chips";

/// Each account that `value` names, as the store has them.
fn accounts_in(value: &mut Value) -> Vec<&mut String> {
    let Value::Object(fields) = value else {
        return vec![];
    };
    let mut found = vec![];
    for (key, field) in fields.iter_mut() {
        match (key.as_str(), field) {
            (ACCOUNT, Value::String(account)) => found.push(account),
            (CHIPS, Value::Array(chips)) => {
                let named = chips
                    .iter_mut()
                    .filter_map(|chip| match chip.get_mut(ACCOUNT) {
                        Some(Value::String(account)) => Some(account),
                        _ => None,
                    });
                found.extend(named);
            }
            _ => {}
        }
    }
    found
}

impl Answers<'_> {
    /// `/v1/settings`: all that was said, and where nothing was, the rule of those of which
    /// there is one.
    pub fn settings(&self) -> StoreResult<Settings> {
        let revision = self.keep.told(self.store)?.0;
        let said = settings_here(self.store)?.into_iter();
        let mut said: Vec<_> = said.filter(|(_, it)| it.value.is_some()).collect();
        let mut settings = Vec::new();
        for name in ONE_OF_EACH {
            let said = said.extract_if(.., |(it, _)| *it == name).next();
            settings.push(self.setting(&name, said.map(|(_, change)| change).as_ref())?);
        }
        self.as_listed(&mut said)?;
        for (name, change) in said {
            settings.push(self.setting(&name, Some(&change))?);
        }
        Ok(Settings {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            settings,
            file: None, // the store does not know
        })
    }

    /// `/v1/settings/<name>/<about>…`
    pub fn one_setting(&self, name: &SettingName) -> StoreResult<OneSetting> {
        let revision = self.keep.told(self.store)?.0;
        let scope = name.scope(self.store.id());
        let said = self.store.setting(&name.key(), &scope)?;
        Ok(OneSetting {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            setting: self.setting(name, said.as_ref())?,
        })
    }

    fn setting(&self, name: &SettingName, said: Option<&SettingChange>) -> StoreResult<Setting> {
        let said = said.filter(|change| change.value.is_some());
        let value = said.and_then(|change| change.value.as_ref());
        let problem = value.and_then(|value| name.settle(value).err());
        let mut about = name.about();
        if let Some((nth, account)) = account_in(name) {
            about[nth] = self.told(account)?;
        }
        let mut holds = name.holding(value);
        for account in holds.as_mut().map(accounts_in).unwrap_or_default() {
            *account = self.told(&AccountId::new(account.as_str()))?;
        }
        Ok(Setting {
            name: name.word(),
            about,
            here: name.is_of_this_computer(),
            value: holds,
            said_at: said.map(|change| Moment(change.at)),
            problem: problem.map(|why| why.to_string()),
            port: None, // the store does not know
        })
    }

    /// An account as every other answer has it. One that nobody knows here stays whole, so
    /// that it is understood when it comes back.
    fn told(&self, account: &AccountId) -> StoreResult<String> {
        let accounts = self.keep.accounts(self.store, self.now)?;
        Ok(match accounts.heard.contains_key(account) {
            true => public_id(account).to_owned(),
            false => account.to_string(),
        })
    }

    /// The other way round: what a setting says of the account that somebody calls `word`.
    fn meant(&self, word: &str) -> StoreResult<Result<AccountId, String>> {
        if word.contains('/') {
            return Ok(Ok(AccountId::new(word)));
        }
        Ok(match self.whose(word)? {
            Ok(Whose::Account(account)) => Ok(account),
            Ok(Whose::Nobody) => Err(format!("\"{word}\" is no account\n")),
            Err(why) => Err(why),
        })
    }

    /// The setting of these words and its value, with the accounts in them as they are stored.
    pub fn understand(
        &self,
        word: &str,
        mut about: Vec<String>,
        mut value: Option<Value>,
    ) -> StoreResult<Result<(SettingName, Option<Value>), String>> {
        let name = match SettingName::of(word, &about) {
            Ok(name) => name,
            Err(why) => return Ok(Err(format!("{why}\n"))),
        };
        let name = match account_in(&name) {
            Some((nth, account)) => {
                about[nth] = match self.meant(account.as_str())? {
                    Ok(account) => account.to_string(),
                    Err(why) => return Ok(Err(why)),
                };
                SettingName::of(word, &about).unwrap_or(name)
            }
            None => name,
        };
        let names_accounts = matches!(name, SettingName::AlertRule(_) | SettingName::MenuBar);
        let accounts = value.as_mut().filter(|_| names_accounts).map(accounts_in);
        for account in accounts.unwrap_or_default() {
            *account = match self.meant(account)? {
                Ok(account) => account.to_string(),
                Err(why) => return Ok(Err(why)),
            };
        }
        let value = value.map(|value| name.settle(&value)).transpose();
        Ok(value
            .map(|value| (name, value))
            .map_err(|why| format!("{why}\n")))
    }

    /// `/v1/projects`, or only those that are `inside` a folder of this computer, or in one
    /// like that pattern.
    pub fn projects(&self, inside: Option<&str>) -> StoreResult<AllProjects> {
        let revision = self.keep.told(self.store)?.0;
        let known = self.keep.projects(self.store, None)?;
        let inside: Option<BTreeSet<_>> =
            inside.map(|folder| known.inside(&[folder.to_owned()]).collect());
        let set_up = SetUp::read(self.store)?;
        let mut budgets = set_up.budgets(self.store, &known, self.zone, self.today())?;
        let worktrees = subfolders::worktrees(self.store, &known)?;
        let mut projects = Vec::new();
        for (id, project) in known.projects.all() {
            if inside.as_ref().is_some_and(|inside| !inside.contains(id)) {
                continue;
            }
            let names = project.names.iter().filter(|name| *name != id);
            let budget = budgets.extract_if(.., |it| it.project == *id).next();
            projects.push(Project {
                is: ProjectIs {
                    id: id.to_string(),
                    name: known.name(id.as_str()).unwrap_or_else(|| id.to_string()),
                    path: known.folder(id.as_str()).map(str::to_owned),
                    repository: known.address(id.as_str()).map(str::to_owned),
                },
                state: known.state(id.as_str()).map(|it| it.as_str().to_owned()),
                also: names.map(ProjectId::to_string).collect(),
                hex: set_up.color(&known, id).map(str::to_owned),
                color_seed: set_up.color_seed(&known, id).map(str::to_owned),
                budget: budget.map(|it| budget_of(&it)),
                worktrees: worktrees.get(id).copied().unwrap_or(0) as u64,
            });
        }
        let pairs = choices(self.store)?.into_iter().map(|choice| Pair {
            project: choice.pair.project.to_string(),
            other: choice.pair.other.to_string(),
            one: choice.pair.one,
            said_at: Moment(choice.at),
        });
        let pairs: Vec<_> = pairs.collect();
        let suggestions = known.projects.suggestions().iter().map(|two| MaybeOne {
            project: two.project.to_string(),
            other: two.other.to_string(),
            why: two.why.to_string(),
        });
        let suggestions: Vec<_> = suggestions.collect();
        let named = known.folded().into_keys().map(|id| id.to_string());
        let named = named.chain(
            pairs
                .iter()
                .flat_map(|it| [it.project.clone(), it.other.clone()]),
        );
        let others: BTreeSet<_> = named.filter(|id| !known.has(id)).collect();
        Ok(AllProjects {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            projects,
            others: others.iter().map(|id| self.part_of_another(id)).collect(),
            pairs,
            suggestions,
        })
    }

    /// What to show for an id that is no project of its own.
    fn part_of_another(&self, id: &str) -> ProjectIs {
        let project = ProjectId::new(id);
        let place = project.place();
        let is_here = project
            .on_machine()
            .is_some_and(|(writer, _)| writer == self.store.id().as_str());
        ProjectIs {
            id: id.to_owned(),
            name: place.rsplit(['/', '\\']).next().unwrap_or(place).to_owned(),
            path: is_here.then(|| place.to_owned()),
            repository: project.is_address().then(|| place.to_owned()),
        }
    }

    /// `/v1/collections`
    /// Puts the collections where the first of them is, in the order that every list has them
    /// in, each with its folders after it. The rest stay as they are.
    fn as_listed(&self, said: &mut Vec<(SettingName, SettingChange)>) -> StoreResult<()> {
        let of = |name: &SettingName| match name {
            SettingName::Collection(id) => Some((id.clone(), false)),
            SettingName::CollectionFolders(id) => Some((id.clone(), true)),
            _ => None,
        };
        let Some(first) = said.iter().position(|(name, _)| of(name).is_some()) else {
            return Ok(());
        };
        let known = self.keep.projects(self.store, None)?;
        let listed = SetUp::read(self.store)?.collections(&known).into_iter();
        let place: BTreeMap<_, _> = listed.enumerate().map(|(nth, it)| (it.id, nth)).collect();
        let mut theirs: Vec<_> = said
            .extract_if(.., |(name, _)| of(name).is_some())
            .collect();
        // Folders of a collection that is not there come last.
        theirs.sort_by_cached_key(|(name, _)| {
            let (id, is_folders) = of(name).unwrap_or_default();
            (
                place.get(&id).copied().unwrap_or(usize::MAX),
                id,
                is_folders,
            )
        });
        said.splice(first..first, theirs);
        Ok(())
    }

    pub fn collections(&self) -> StoreResult<Collections> {
        let revision = self.keep.told(self.store)?.0;
        let known = self.keep.projects(self.store, None)?;
        let all = SetUp::read(self.store)?.collections(&known).into_iter();
        let ids = |ids: Vec<ProjectId>| ids.iter().map(ProjectId::to_string).collect();
        let collections = all.map(|held| Collection {
            id: held.id,
            name: held.is.name,
            hex: held.is.hex,
            order: held.is.order,
            projects: ids(held.is.projects),
            inside: held.is.inside,
            except: ids(held.is.except),
            folders: held.folders,
            holds: ids(held.projects.into_iter().collect()),
        });
        Ok(Collections {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            revision,
            collections: collections.collect(),
        })
    }
}

/// The account that a name is about, and which of its parts that is.
fn account_in(name: &SettingName) -> Option<(usize, &AccountId)> {
    match name {
        SettingName::AlertsMutedUntil { account, .. } => Some((1, account.as_ref()?)),
        SettingName::AccountName(account) => Some((0, account)),
        _ => None,
    }
}

fn budget_of(used: &BudgetUse) -> Budget {
    Budget {
        on: used.budget.on,
        day_usd: used.budget.day_usd,
        week_usd: used.budget.week_usd,
        used_today_usd: usd(used.today),
        used_in_week_usd: usd(used.week),
    }
}
