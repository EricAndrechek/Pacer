//! What Pacer knows, and the rules that need nothing but what it knows.
//!
//! Facts ([`Fact`]) are what was observed: written once, keyed so that two
//! machines can merge their histories in any order. Everything else (cost,
//! projects, totals) is worked out from them and can always be rebuilt.
//!
//! Nothing here reads a file, a clock or the network, and the crate compiles to
//! WebAssembly: the same counting runs in a daemon, a command and a hub.

mod account;
mod batch_file;
mod clock;
pub mod early;
mod error;
mod fact;
mod folder;
pub mod gate;
mod ids;
mod limit;
mod machine;
mod model_name;
mod open;
pub mod price;
mod project;
mod record;
mod request;
mod session;
mod setting;
pub mod settings;
mod time;
mod tokens;
mod total;

pub use account::{
    AccountLink, AccountLinks, Evidence, LoginEnd, LoginsLeft, Renew, Switcher, UNDER_WAY_MS,
};
pub use batch_file::{BatchError, BatchFile, BatchHeader, read_batch, write_batch};
pub use clock::{CLOCK_SLACK_MS, FromLater, nobody_after, put_back};
pub use error::{ErrorKind, ProviderError, settle_errors};
pub use fact::{Extras, Fact, FactKey, Invalid};
pub use folder::{FolderObservation, FolderState, Remote, RemoteAddress, Repository};
pub use ids::{
    AccountId, LoginId, ModelId, ProjectId, ProviderId, SessionId, SourceId, TurnId, Unit,
    WindowId, WriterId,
};
pub use limit::{
    ASKING_SOURCES, Amount, AtEnd, LIMIT_BUCKET_MS, LimitId, LimitModel, LimitReading, LimitScope,
    WindowKind, same_cycle, settle_limits,
};
pub use machine::{MachineObservation, StoreFile};
pub use model_name::model_display_name;
pub use project::{
    Inside, PROJECT_RULES, Project, ProjectChoice, ProjectPair, Projects, Suggestion, Why,
    projects_of,
};
pub use record::{FORMAT_VERSION, Record, RecordError, read_record, write_record};
pub use request::{ReportedCost, Request, RequestId, TRANSCRIPT, settle};
pub use session::{SessionEvent, SessionEventKind};
pub use setting::{SettingChange, SettingScope};
pub use time::{Day, Month, SLOT_MS, Slot, SlotSpan, UtcMs, Zone};
pub use tokens::{Cost, NanoUsd, Tally, TokenTotals, Tokens, Usage};
pub use total::UsageTotal;
