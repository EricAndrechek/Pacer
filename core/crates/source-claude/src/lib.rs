//! Everything that knows Claude Code. The rest of Pacer sees facts.
//!
//! One module for each way Claude Code leaves a trace, so that one can change or
//! go without touching the others. Only [`Transcripts`] gives a request its
//! message id: it is the record, and whatever is pushed sooner is completed by it
//! (`pacer_domain::settle`).

mod readings;
pub mod settings;
mod telemetry;
mod transcript;

use pacer_domain::ProviderId;

pub use readings::{API_WINDOWS, ApiWindow, Inbox, PLUGIN_USAGE};
pub use telemetry::{
    Telemetry, already_set as telemetry_already_set, settings as telemetry_settings,
};
pub use transcript::{ClientVersion, Places, Transcripts, Used};

/// Claude Code, in every fact these sources write.
pub fn provider() -> ProviderId {
    ProviderId::new("claude-code")
}
