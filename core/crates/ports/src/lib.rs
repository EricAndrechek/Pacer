//! The interfaces between Pacer's engine and everything it can be given.
//!
//! An interface is here only when it has two implementations now (the in-memory
//! one in [`testing`] counts) or certainly soon. Everything is synchronous: the
//! store is a local file, and a source runs on a thread the engine owns. The
//! values that cross are owned facts and answers, never a row or a handle.
//!
//! No error here has room for another library's message: it can quote a path, an
//! address or a token, and an error ends up in a log or on a screen. What is said
//! is fixed text, and the library's code or HTTP status beside it.
//!
//! ```
//! let error = pacer_ports::SourceError::Failed { what: "reading a transcript", code: Some(13) };
//! assert_eq!(error.to_string(), "reading a transcript failed (code 13)");
//! ```
//! ```compile_fail,E0597
//! let message = std::fs::read_to_string("/none").unwrap_err().to_string();
//! let error = pacer_ports::SourceError::Failed { what: &message, code: None };
//! ```

mod folder;
mod forecast;
mod gaps;
mod platform;
mod source;
mod spend;
mod store;
mod web;

use std::fmt;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use folder::Folders;
pub use forecast::{
    Ask, AtReset, Compared, Forecasts, Holder, Kind, LiveAsk, LiveNow, Outlook, RuleSaid, Unsaid,
};
pub use gaps::{Gap, Gaps, Missed, Why};
pub use platform::{
    Clock, CredentialReader, CredentialRef, Host, Keychain, KeychainItem, Notice, Notifier,
    OnChange, OnPressed, Permission, PlatformError, Pressed, Programs, Secret, Vault, WatchGuard,
    Watcher,
};
pub use source::{Pass, Provider, PushSource, SourceError, Stop, Told, UsageSource, Wake};
pub use spend::{
    AtMidnight, AtMonthEnd, DaysFrom, MonthOutlook, QUARTERS_OF_A_DAY, SpendAsk, SpendForecasts,
    SpendOutlook, SpendUnsaid, Spender,
};
pub use store::{
    Answer, Batch, Bucket, ChangeSet, Checkpoint, CountedPage, CountedRequest, Cursor, Deriver,
    Dim, EndedLimit, Filter, FolderLooks, Grain, Ledger, MOST_OF_HELPERS, Mark, OwnRequest,
    Portion, Reached, Readings, Rederive, Revision, SessionPlace, SessionQuery, SessionSummary,
    Store, StoreError, StoreResult, Topic, UsageQuery, UsageRow, Views, WriterRole,
};
pub use web::{Letter, NetworkError, Post, Question, Reply, Web};

/// How every error here says that something failed.
pub(crate) fn failed(f: &mut fmt::Formatter<'_>, what: &str, code: Option<i32>) -> fmt::Result {
    match code {
        Some(code) => write!(f, "{what} failed (code {code})"),
        None => write!(f, "{what} failed"),
    }
}
