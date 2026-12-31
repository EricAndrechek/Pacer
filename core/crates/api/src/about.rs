//! `/`: who is answering. What a command asks before it trusts a daemon.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

use pacer_domain::{ProviderId, SourceId};
use serde::{Deserialize, Serialize};

use crate::SCHEMA_VERSION;

/// The name of the daemon's socket in Pacer's data folder.
pub const SOCKET: &str = "pacer.sock";

/// Asked as `/?fresh`, the daemon first takes in what it heard of, instead of waiting a
/// moment for more to come.
pub const FRESH: &str = "fresh";

/// Where a command of this computer asks all that one look at the limits needs, in one
/// question (`core/docs/api.md`). At the socket only.
pub const LOOK: &str = "/v1/look";

/// Where the small program that a session starts for `pacer gate` and `pacer status`
/// (`pacer-gate`) has the daemon run the command for it, in one request (`core/docs/api.md`).
/// At the socket only, and only for its owner.
pub const RUN: &str = "/v1/run";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    pub name: Cow<'static, str>,
    pub version: Cow<'static, str>,
    /// Which of two builds of one version is the newer one, by the larger number. Only of a
    /// program that comes in an app, where somebody can have another one beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<u64>,
    pub schema_version: u32,
    /// The store it keeps, to tell it from a daemon with another data folder.
    pub store: String,
    /// The version of the file it keeps that in. Two builds of one version can differ in it,
    /// and then one cannot read what the other writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_version: Option<u32>,
    /// Sources of which everything is in the store and that are watched, so that it
    /// stays so, by their [`source_name`]. A command need not look at these.
    pub up_to_date: Vec<String>,
    /// Folders nobody has looked at yet, whose projects go by their paths until then.
    pub folders_left: usize,
    pub endpoints: Vec<Cow<'static, str>>,
    /// Where agents may send what they say of themselves, once there is a door for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<Telemetry>,
    /// How it stands with the API's port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<Port>,
    /// The variable that this daemon was started with, as `DO_NOT_TRACK`, and tells
    /// Pacer's makers nothing for, whatever the switches say. Another shell cannot see it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports_off_by: Option<Cow<'static, str>>,
    /// Where alerts are on: whether the system shows them, `shown`, `refused`, `not_asked` or
    /// `nowhere`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Cow<'static, str>>,
    /// How many requests were read whole since the daemon started, by door and route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<Requests>,
    /// The file that paused sessions wait on (`core/docs/gate.md`, "A wait with no process"),
    /// while this daemon keeps it as it should be: written since it began, and its last look
    /// and its last write did not fail. A gate hands it on to whoever pauses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_file: Option<String>,
}

/// By door (`socket`, `port`, `telemetry`), then by route: a path of [`About::endpoints`],
/// `/`, `/v1/settings/` for every setting, `/v1/logs` at the door for telemetry, and `other`
/// for anything else. Doors and routes that nobody came to are left out.
pub type Requests = BTreeMap<String, BTreeMap<String, u64>>;

/// For whoever wants to know whether telemetry arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Telemetry {
    pub port: u16,
    /// A [`Moment`](crate::Moment): when something came that could be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_received_at: Option<String>,
    /// Messages refused since the daemon runs, as with a wrong token.
    pub refused: u64,
    /// And those that were thrown away, as more came than could be stored. Their sender
    /// was told that all is well: nobody's work has to wait for this.
    #[serde(default)]
    pub dropped: u64,
}

/// What became of the setting `api.port`. No sentence in it names the address, so that it can
/// be shown to anybody.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Port {
    /// Where it answers now, as `http://127.0.0.1:7223`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Why it does not, though somebody turned it on, or answers nobody there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// There is a token, and whoever comes there has to have it.
    pub asks_for_token: bool,
}

/// As in [`About::up_to_date`]: the source, and a number that stands for the folders it
/// reads. A command may read others than the daemon, as with another
/// `CLAUDE_CONFIG_DIR`, and then has to look for itself.
pub fn source_name(agent: &ProviderId, source: &SourceId, folders: &[PathBuf]) -> String {
    let mut number = DefaultHasher::new();
    folders.hash(&mut number);
    let number = number.finish();
    format!("{}/{} {number:016x}", agent.as_str(), source.as_str())
}

impl About {
    pub const NAME: &'static str = "Pacer";

    pub fn new(version: &'static str, store: String, endpoints: &[&'static str]) -> Self {
        Self {
            name: Self::NAME.into(),
            version: version.into(),
            build: None,
            schema_version: SCHEMA_VERSION,
            store,
            store_version: None,
            up_to_date: vec![],
            folders_left: 0,
            endpoints: endpoints.iter().map(|path| Cow::from(*path)).collect(),
            telemetry: None,
            port: None,
            reports_off_by: None,
            notices: None,
            requests: None,
            room_file: None,
        }
    }
}
