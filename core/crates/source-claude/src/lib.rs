//! Everything that knows Claude Code. The rest of Pacer sees facts.
//!
//! One module for each way Claude Code leaves a trace, so that one can change or
//! go without touching the others. Only [`Transcripts`] gives a request its
//! message id: it is the record, and whatever is pushed sooner is completed by it
//! (`pacer_domain::settle`).

mod logins;
mod readings;
pub mod settings;
mod telemetry;
mod transcript;

use pacer_domain::ProviderId;

pub use logins::{
    Added, Around, Asking, Checked, DESKTOP_KEY, DesktopKey, Hindrance, Last, LoginSeen,
    LoginState, NoLogin, Outcome, Place, Removed, Round, TokenRow, TokenSource, check, id_of_token,
    keychain_item, logins, mac, signed_in_at, switcher_now,
};
pub use readings::{API_WINDOWS, ApiWindow, Inbox, PLUGIN_USAGE};
pub use telemetry::Telemetry;
pub use transcript::{
    ClientVersion, NO_FOLDER, Places, Transcripts, Used, helper_marks, is_of_desktop,
};

/// Claude Code, in every fact these sources write.
pub fn provider() -> ProviderId {
    ProviderId::new("claude-code")
}
