//! The interfaces between Pacer's engine and everything it can be given.
//!
//! An interface is here only when it has two implementations now (the in-memory
//! one in [`testing`] counts) or certainly soon. Everything is synchronous: the
//! store is a local file, and a source runs on a thread the engine owns. The
//! values that cross are owned facts and answers, never a row or a handle.

mod platform;
mod source;
mod store;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use platform::{
    Clock, CredentialReader, CredentialRef, Notice, Notifier, OnChange, Permission, PlatformError,
    Secret, WatchGuard, Watcher,
};
pub use source::{Pass, Provider, PushSource, SourceError, Stop, UsageSource, Wake};
pub use store::{
    Answer, Batch, Bucket, ChangeSet, Checkpoint, Cursor, Deriver, Dim, Filter, FolderLooks, Grain,
    Ledger, Rederive, Revision, SessionPlace, SessionQuery, SessionSummary, Store, StoreError,
    StoreResult, Topic, UsageQuery, UsageRow, Views, WriterRole,
};
