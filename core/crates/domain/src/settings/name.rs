//! The names of settings, and what goes with a name: where it holds, what its value has to be,
//! and what is the rule where nobody said anything.

use serde_json::Value;

use super::{
    AccountName, AlertRule, ApiPort, Collection, CollectionFolders, DayCostAlert, DaySummary,
    DesktopFolders, EARLY_RESET_IS_ON, LimitAlert, MenuBar, ProjectBudget, ProjectColor,
    SettingValue, SpareFolders, Switched,
};
use crate::{
    AccountId, Extras, FactKey, Invalid, ProjectId, ProjectPair, ProviderId, SettingChange,
    SettingScope, UtcMs, WriterId,
};

/// One setting, as `core/docs/settings.md` lists them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingName {
    /// Of two, whichever comes first.
    ProjectPair(ProjectId, ProjectId),
    ProjectColor(ProjectId),
    ProjectBudget(ProjectId),
    Collection(String),
    CollectionFolders(String),
    AlertLimit {
        agent: ProviderId,
        /// [`crate::LimitReading::identity`]
        limit: String,
    },
    AlertRule(String),
    AlertDayCost,
    AlertReset,
    AlertEarlyReset,
    AlertDaySummary,
    /// That an account's login ends within a day, and that it was signed out.
    AlertLogin,
    /// Whether the thresholds of `alert.limit` are judged on live estimates too.
    AlertEstimates,
    /// Whether this computer says any alert.
    AlertsOn,
    AlertsMutedUntil {
        agent: ProviderId,
        /// `None` where nobody knows whose the limit is.
        account: Option<AccountId>,
        limit: String,
    },
    OnlineLimits,
    OnlinePrices,
    OnlineKeychain,
    /// Whether Claude Desktop's logins may be read, with its key in a Mac's keychain.
    OnlineDesktop,
    UpdateAutomatic,
    /// Where the API answers beside the socket, if anywhere.
    ApiPort,
    AccountName(AccountId),
    /// Where Claude Desktop keeps its sessions too, beside the usual place.
    DesktopFolders,
    /// Whose work waits for spare capacity on another login.
    SpareFolders,
    /// What a menu bar or a tray shows.
    MenuBar,
    /// Whether Pacer tells its makers when it crashes, and how long things take.
    TelemetryCrashes,
    /// Whether Pacer tells its makers once a day how it is used.
    TelemetryUsage,
}

/// Those of which there is one, in the order they are listed.
pub const ONE_OF_EACH: [SettingName; 18] = [
    SettingName::AlertDayCost,
    SettingName::AlertReset,
    SettingName::AlertEarlyReset,
    SettingName::AlertDaySummary,
    SettingName::AlertLogin,
    SettingName::AlertEstimates,
    SettingName::AlertsOn,
    SettingName::OnlineLimits,
    SettingName::OnlinePrices,
    SettingName::OnlineKeychain,
    SettingName::OnlineDesktop,
    SettingName::UpdateAutomatic,
    SettingName::ApiPort,
    SettingName::DesktopFolders,
    SettingName::SpareFolders,
    SettingName::MenuBar,
    SettingName::TelemetryCrashes,
    SettingName::TelemetryUsage,
];

const PAIR: &str = "project.pair";
const COLOR: &str = "project.color";
const BUDGET: &str = "project.budget";
const COLLECTION: &str = "collection";
const FOLDERS: &str = "collection.folders";
const LIMIT: &str = "alert.limit";
const RULE: &str = "alert.rule";
const MUTED: &str = "alerts.muted_until";
const ACCOUNT: &str = "account.name";

/// Those that are about something, and the number of parts it takes to say what.
const ABOUT: [(&str, usize); 9] = [
    (PAIR, 2),
    (COLOR, 1),
    (BUDGET, 1),
    (COLLECTION, 1),
    (FOLDERS, 1),
    (LIMIT, 2),
    (RULE, 1),
    (MUTED, 3),
    (ACCOUNT, 1),
];

const NO_SUCH: Invalid = Invalid {
    field: "the name",
    problem: "is none that a setting has",
};

/// Every word a name begins with, and how many parts after it say what it is about.
pub fn words() -> impl Iterator<Item = (&'static str, usize)> {
    let one_of_each = ONE_OF_EACH.into_iter().map(|one| (one.word(), 0));
    one_of_each.chain(ABOUT)
}

impl SettingName {
    /// `about` is what comes after the word, part by part. The last part takes what is left
    /// over, for somebody who types a path as it is.
    pub fn of(word: &str, about: &[String]) -> Result<Self, Invalid> {
        let one = ONE_OF_EACH.into_iter().find(|one| one.word() == word);
        if let Some(one) = one.filter(|_| about.is_empty()) {
            return Ok(one);
        }
        let mut known = ABOUT.into_iter().filter(|(known, _)| *known == word);
        let (word, parts) = known.next().ok_or(NO_SUCH)?;
        if about.len() < parts {
            return Err(Invalid {
                field: "the name",
                problem: "does not say all of what the setting is about",
            });
        }
        let (first, last) = about.split_at(parts - 1);
        let last = last.join("/");
        let first = |nth: usize| first[nth].clone();
        let name = match word {
            PAIR => Self::ProjectPair(ProjectId::new(first(0)), ProjectId::new(last)),
            COLOR => Self::ProjectColor(ProjectId::new(last)),
            BUDGET => Self::ProjectBudget(ProjectId::new(last)),
            COLLECTION => Self::Collection(last),
            FOLDERS => Self::CollectionFolders(last),
            LIMIT => Self::AlertLimit {
                agent: ProviderId::new(first(0)),
                limit: last,
            },
            RULE => Self::AlertRule(last),
            ACCOUNT => Self::AccountName(AccountId::new(last)),
            _ => Self::AlertsMutedUntil {
                agent: ProviderId::new(first(0)),
                account: Some(first(1))
                    .filter(|it| !it.is_empty())
                    .map(AccountId::new),
                limit: last,
            },
        };
        name.is_whole().then_some(name).ok_or(Invalid {
            field: "the name",
            problem: "has an empty part",
        })
    }

    fn is_whole(&self) -> bool {
        match self {
            Self::AlertsMutedUntil { agent, limit, .. } => {
                !agent.as_str().is_empty() && !limit.is_empty()
            }
            name => !name.about().iter().any(String::is_empty),
        }
    }

    /// The name as it is in the store. `None` for another one, of a newer Pacer or of nobody.
    pub fn read(key: &str) -> Option<Self> {
        let mut parts = FactKey::parts(key).into_iter();
        let name = Self::of(&parts.next()?, &parts.collect::<Vec<_>>()).ok()?;
        // Each has one spelling, or two changes of one setting would both stand.
        (name.key() == key).then_some(name)
    }

    pub fn word(&self) -> &'static str {
        match self {
            Self::ProjectPair(..) => PAIR,
            Self::ProjectColor(_) => COLOR,
            Self::ProjectBudget(_) => BUDGET,
            Self::Collection(_) => COLLECTION,
            Self::CollectionFolders(_) => FOLDERS,
            Self::AlertLimit { .. } => LIMIT,
            Self::AlertRule(_) => RULE,
            Self::AlertDayCost => "alert.day_cost",
            Self::AlertReset => "alert.reset",
            Self::AlertEarlyReset => "alert.early_reset",
            Self::AlertDaySummary => "alert.day_summary",
            Self::AlertLogin => "alert.login",
            Self::AlertEstimates => "alert.estimates",
            Self::AlertsOn => "alerts.on",
            Self::AlertsMutedUntil { .. } => MUTED,
            Self::AccountName(_) => ACCOUNT,
            Self::OnlineLimits => "online.limits",
            Self::OnlinePrices => "online.prices",
            Self::OnlineKeychain => "online.keychain",
            Self::OnlineDesktop => "online.desktop",
            Self::UpdateAutomatic => "update.automatic",
            Self::ApiPort => "api.port",
            Self::DesktopFolders => "desktop.folders",
            Self::SpareFolders => "spare.folders",
            Self::MenuBar => "menubar",
            Self::TelemetryCrashes => "telemetry.crashes",
            Self::TelemetryUsage => "telemetry.usage",
        }
    }

    /// What it is about, part by part: empty where there is one for everything.
    pub fn about(&self) -> Vec<String> {
        match self {
            Self::ProjectPair(a, b) => vec![a.min(b).to_string(), a.max(b).to_string()],
            Self::ProjectColor(project) | Self::ProjectBudget(project) => {
                vec![project.to_string()]
            }
            Self::Collection(id) | Self::CollectionFolders(id) | Self::AlertRule(id) => {
                vec![id.clone()]
            }
            Self::AccountName(account) => vec![account.to_string()],
            Self::AlertLimit { agent, limit } => vec![agent.to_string(), limit.clone()],
            Self::AlertsMutedUntil {
                agent,
                account,
                limit,
            } => {
                let account = account.as_ref().map(AccountId::to_string);
                let account = account.unwrap_or_default();
                vec![agent.to_string(), account, limit.clone()]
            }
            Self::AlertDayCost
            | Self::AlertReset
            | Self::AlertEarlyReset
            | Self::AlertDaySummary
            | Self::AlertLogin
            | Self::AlertEstimates
            | Self::AlertsOn
            | Self::OnlineLimits
            | Self::OnlinePrices
            | Self::OnlineKeychain
            | Self::OnlineDesktop
            | Self::UpdateAutomatic
            | Self::ApiPort
            | Self::DesktopFolders
            | Self::SpareFolders
            | Self::MenuBar
            | Self::TelemetryCrashes
            | Self::TelemetryUsage => vec![],
        }
    }

    /// The name in the store.
    pub fn key(&self) -> String {
        let about = self.about();
        let parts = std::iter::once(self.word()).chain(about.iter().map(String::as_str));
        FactKey::join(&parts.collect::<Vec<_>>())
            .as_str()
            .to_owned()
    }

    /// On this computer, or on every one.
    pub fn is_of_this_computer(&self) -> bool {
        match self {
            Self::ProjectPair(..)
            | Self::ProjectColor(_)
            | Self::ProjectBudget(_)
            | Self::Collection(_)
            | Self::AlertLimit { .. }
            | Self::AlertRule(_)
            | Self::AlertDayCost
            | Self::AlertReset
            | Self::AlertEarlyReset
            | Self::AlertDaySummary
            | Self::AlertLogin
            | Self::AlertEstimates
            | Self::AccountName(_)
            // What a person chose, which is theirs on every computer they have.
            | Self::MenuBar
            | Self::TelemetryCrashes
            | Self::TelemetryUsage => false,
            Self::CollectionFolders(_)
            | Self::AlertsOn
            | Self::AlertsMutedUntil { .. }
            | Self::OnlineLimits
            | Self::OnlinePrices
            | Self::OnlineKeychain
            | Self::OnlineDesktop
            | Self::UpdateAutomatic
            | Self::ApiPort
            | Self::DesktopFolders
            | Self::SpareFolders => true,
        }
    }

    /// Where a change of it made on the computer `here` holds.
    pub fn scope(&self, here: &WriterId) -> SettingScope {
        match self.is_of_this_computer() {
            true => SettingScope::Machine(here.clone()),
            false => SettingScope::Everywhere,
        }
    }

    /// `value` in the one way that it is written, or what is wrong with it.
    pub fn settle(&self, value: &Value) -> Result<Value, Invalid> {
        match self {
            Self::ProjectPair(a, b) => {
                let pair = ProjectPair::read(value)?;
                let said = Self::ProjectPair(pair.project.clone(), pair.other.clone());
                let named = Self::ProjectPair(a.clone(), b.clone());
                if said.about() != named.about() {
                    return Err(Invalid {
                        field: "the value",
                        problem: "is about other projects than the name",
                    });
                }
                Ok(pair.value())
            }
            Self::ProjectColor(_) => settled::<ProjectColor>(value),
            Self::ProjectBudget(_) => settled::<ProjectBudget>(value),
            Self::Collection(_) => settled::<Collection>(value),
            Self::CollectionFolders(_) => settled::<CollectionFolders>(value),
            Self::AlertLimit { .. } => settled::<LimitAlert>(value),
            Self::AlertRule(_) => settled::<AlertRule>(value),
            Self::AlertDayCost => settled::<DayCostAlert>(value),
            Self::AlertReset | Self::AlertEarlyReset | Self::AlertLogin | Self::AlertEstimates => {
                settled::<Switched>(value)
            }
            Self::AlertDaySummary => settled::<DaySummary>(value),
            Self::AlertsMutedUntil { .. } => settled::<UtcMs>(value),
            Self::AlertsOn
            | Self::OnlineLimits
            | Self::OnlinePrices
            | Self::OnlineKeychain
            | Self::OnlineDesktop
            | Self::UpdateAutomatic
            | Self::TelemetryCrashes
            | Self::TelemetryUsage => settled::<bool>(value),
            Self::ApiPort => settled::<ApiPort>(value),
            Self::AccountName(_) => settled::<AccountName>(value),
            Self::DesktopFolders => settled::<DesktopFolders>(value),
            Self::SpareFolders => settled::<SpareFolders>(value),
            Self::MenuBar => settled::<MenuBar>(value),
        }
    }

    /// What is the rule where nobody said anything, if there is one that is the same for
    /// everybody.
    pub fn unless_said(&self) -> Option<Value> {
        match self {
            Self::AlertLimit { limit, .. } => Some(LimitAlert::unless_said(limit).value()),
            Self::AlertDayCost => Some(DayCostAlert::default().value()),
            Self::AlertReset | Self::AlertEstimates => Some(Switched::to(false).value()),
            Self::AlertEarlyReset => Some(Switched::to(EARLY_RESET_IS_ON).value()),
            // Signed out, an account's sessions stop.
            Self::AlertLogin => Some(Switched::to(true).value()),
            Self::AlertDaySummary => Some(DaySummary::default().value()),
            // Off until the person is asked, as a system asks them first; and Desktop's key
            // brings up a dialog.
            Self::AlertsOn | Self::OnlineDesktop => Some(false.into()),
            // Claude Code's item is read by Apple's own tool without a dialog, and the Mac app
            // does not ask the server with it any more: it asks the daemon.
            Self::OnlineLimits
            | Self::OnlinePrices
            | Self::OnlineKeychain
            | Self::TelemetryCrashes
            | Self::TelemetryUsage => Some(true.into()),
            Self::ApiPort => Some(ApiPort::default().value()),
            Self::DesktopFolders => Some(DesktopFolders::default().value()),
            Self::SpareFolders => Some(SpareFolders::default().value()),
            // Depends on who put the program here.
            Self::UpdateAutomatic
            | Self::ProjectPair(..)
            | Self::ProjectColor(_)
            | Self::ProjectBudget(_)
            | Self::Collection(_)
            | Self::CollectionFolders(_)
            | Self::AlertRule(_)
            | Self::AlertsMutedUntil { .. }
            | Self::AccountName(_)
            // Each client has its own: a menu bar is not a tray.
            | Self::MenuBar => None,
        }
    }

    /// What holds once `said` was said of it. A value that cannot be used counts as none,
    /// but a switch with one is off: what some other word turns on nobody here knows.
    pub fn holding(&self, said: Option<&Value>) -> Option<Value> {
        let is_switch = matches!(
            self,
            Self::AlertsOn
                | Self::OnlineLimits
                | Self::OnlinePrices
                | Self::OnlineKeychain
                | Self::OnlineDesktop
                | Self::UpdateAutomatic
                | Self::TelemetryCrashes
                | Self::TelemetryUsage
        );
        match said.map(|said| self.settle(said)) {
            Some(Ok(value)) => Some(value),
            Some(Err(_)) if is_switch => Some(false.into()),
            Some(Err(_)) | None => self.unless_said(),
        }
    }

    /// `value`, with what was there `before` and nobody knows who sets another.
    pub fn going_on(&self, value: Option<Value>, before: Option<&Value>) -> Option<Value> {
        match self {
            Self::ProjectColor(_) => ProjectColor::keeping_seed(value, before),
            _ => value,
        }
    }

    /// `None` takes back whatever was said.
    pub fn change(&self, value: Option<Value>, at: UtcMs, writer: WriterId) -> SettingChange {
        SettingChange {
            key: self.key(),
            scope: self.scope(&writer),
            value,
            at,
            writer,
            extras: Extras::default(),
        }
    }
}

fn settled<T: SettingValue>(value: &Value) -> Result<Value, Invalid> {
    T::read(value).map(|read| read.value())
}

impl SettingValue for bool {
    fn read(value: &Value) -> Result<Self, Invalid> {
        value.as_bool().ok_or(Invalid {
            field: "the value",
            problem: "is neither true nor false",
        })
    }
}

impl SettingValue for UtcMs {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let at = value.as_i64().map(UtcMs);
        let is_plausible = |at: &UtcMs| *at >= UtcMs(0) && *at < UtcMs::END;
        at.filter(is_plausible).ok_or(Invalid {
            field: "the value",
            problem: "is not a moment in milliseconds since 1970",
        })
    }
}
