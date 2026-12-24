//! What people set up: `/v1/settings`, and what that comes to, `/v1/projects` and
//! `/v1/collections`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::asked::is_none;
use crate::{Moment, Port, ProjectIs};

/// What the path of each setting begins with.
pub const SETTING: &str = "/v1/settings/";

/// Where the token of the API's port is set and taken away. It is told nowhere.
pub const TOKEN: &str = "/v1/api-token";

/// Where the Mac app says that it has carried its own switches of what Pacer tells its makers
/// into the settings (`core/docs/reports.md`).
pub const CARRIED: &str = "/v1/reports/carried";

/// The one setting with more to it than what was said: somebody else can have the port.
const PORT: &str = "api.port";

/// Where the setting `name` about these is read and changed. A part can have anything in it.
pub fn setting_path(name: &str, about: &[String]) -> String {
    let mut path = format!("{SETTING}{name}");
    for part in about {
        path.push('/');
        for byte in part.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~:".contains(&byte) {
                path.push(char::from(byte));
            } else {
                path += &format!("%{byte:02X}");
            }
        }
    }
    path
}

/// `/v1/settings`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    pub settings: Vec<Setting>,
    /// Where they are kept in a file too. Absent where none is, as when nobody knows where.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<SettingsFile>,
}

/// The settings file, `core/docs/settings.md` has it: where it is, and what in it Pacer cannot
/// use. What it can use holds, and the rest is left in the file as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<FileProblem>,
    /// Why it cannot be read or written at all, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

/// A line of the file that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileProblem {
    /// Counted from 1.
    pub line: u64,
    /// The setting it would be, as `pacer config` takes its name, where that can be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Why not, in a sentence.
    pub problem: String,
}

/// `/v1/settings/<name>/<about>…`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OneSetting {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    #[serde(flatten)]
    pub setting: Setting,
}

impl Settings {
    pub fn with_file(mut self, file: Option<SettingsFile>) -> Self {
        self.file = file;
        self
    }

    pub fn with_port(mut self, port: &Port) -> Self {
        let mut settings = self.settings.iter_mut();
        if let Some(setting) = settings.find(|it| it.name == PORT) {
            setting.port = Some(port.clone());
        }
        self
    }
}

impl OneSetting {
    /// The same, if it is the one that this is about.
    pub fn with_port(mut self, port: &Port) -> Self {
        if self.setting.name == PORT {
            self.setting.port = Some(port.clone());
        }
        self
    }
}

/// [`TOKEN`]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiToken {
    pub schema_version: u32,
    pub is_set: bool,
}

/// [`CARRIED`]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Carried {
    pub schema_version: u32,
    /// Whether the switches hold here: always, but in a Mac app that has not carried its own.
    pub carried: bool,
}

/// A setting, as it stands.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    /// One of the words of `core/docs/settings.md`.
    pub name: &'static str,
    /// What it is about, part by part. Nothing where there is one for everything.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    /// For this computer alone, or for every one.
    pub here: bool,
    /// What holds. Absent where nothing was said and no rule is the same for everybody.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// When somebody said so. Absent where nobody did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said_at: Option<Moment>,
    /// Why what was said is not what holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// Of `api.port` alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<Port>,
}

/// `/v1/projects`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllProjects {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    pub projects: Vec<Project>,
    /// What to show for the ids of the other lists that are no project of their own.
    pub others: Vec<ProjectIs>,
    /// What people said about two of them.
    pub pairs: Vec<Pair>,
    /// Two that may be one, and nobody said anything yet.
    pub suggestions: Vec<MaybeOne>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(flatten)]
    pub is: ProjectIs,
    /// What was at its folder on this computer when somebody looked last: `repository`,
    /// `plain` or `gone`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Every other name that counts for it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// What somebody chose to draw it in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
    /// And what the app before this one made its colour of, where an import brought that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_seed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// In how many worktrees of its repository an agent ran, besides the repository itself:
    /// those of every subfolder of `/v1/usage?by=subfolder` together, of all time.
    #[serde(skip_serializing_if = "is_none")]
    pub worktrees: u64,
}

/// In dollars, and what was used of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Budget {
    pub on: bool,
    #[serde(rename = "dayUSD", skip_serializing_if = "Option::is_none")]
    pub day_usd: Option<f64>,
    #[serde(rename = "weekUSD", skip_serializing_if = "Option::is_none")]
    pub week_usd: Option<f64>,
    #[serde(rename = "usedTodayUSD")]
    pub used_today_usd: f64,
    /// Today and on the six days before.
    #[serde(rename = "usedInWeekUSD")]
    pub used_in_week_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pair {
    pub project: String,
    /// What both are shown as, if they are one.
    pub other: String,
    pub one: bool,
    pub said_at: Moment,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MaybeOne {
    pub project: String,
    pub other: String,
    pub why: String,
}

/// `/v1/collections`
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collections {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    pub collections: Vec<Collection>,
}

/// As it was set up, and what is in it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
    pub order: i64,
    pub projects: Vec<String>,
    pub inside: Vec<String>,
    pub except: Vec<String>,
    /// Of this computer.
    pub folders: Vec<String>,
    /// The id of every project in it.
    pub holds: Vec<String>,
}
