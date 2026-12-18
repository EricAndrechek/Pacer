//! The store: facts in, answers out.
//!
//! **Who writes, and for how long.** One [`Ledger`] exists at a time among every
//! process that opens the same store. A daemon holds it for as long as it runs.
//! With no daemon, a command takes it, catches up, and lets go:
//!
//! ```text
//! match store.writer(WriterRole::Command) {
//!     Ok(ledger)                    => catch up, then drop it
//!     Err(Busy(WriterRole::Command)) => another command is catching up: wait, then read
//!     Err(Busy(WriterRole::Daemon))  => the daemon keeps it fresh: read
//! }
//! answer from the store
//! ```
//!
//! Where a source stopped reading is asked of the ledger and not of the store,
//! so it is always read after the right to write was taken: of two commands that
//! start together, the second finds nothing left to do.

use std::cmp::Reverse;
use std::error::Error;
use std::fmt;

use pacer_domain::{
    AccountId, Day, Fact, FolderObservation, Invalid, LimitReading, ModelId, Month, NanoUsd,
    ProjectId, ProviderId, Record, Request, SessionId, SettingChange, SettingScope, Slot, SlotSpan,
    SourceId, Usage, UtcMs, WindowId, WriterId, Zone,
};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug)]
pub enum StoreError {
    /// Someone else holds the ledger.
    Busy(WriterRole),
    /// Written by a newer Pacer. Nothing here may guess at its contents.
    NewerSchema { found: u32, supported: u32 },
    /// The totals were worked out under other prices or project rules. Run
    /// [`Ledger::rederive`] before applying anything.
    RulesChanged,
    /// A fact in the batch breaks [`Fact::check`]. The whole batch was refused.
    Invalid(Invalid),
    /// The file cannot be trusted.
    Corrupt(String),
    /// Anything else the store's own library reported.
    Failed(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy(WriterRole::Daemon) => f.write_str("the daemon is writing to the store"),
            Self::Busy(WriterRole::Command) => {
                f.write_str("another command is writing to the store")
            }
            Self::NewerSchema { found, supported } => {
                write!(
                    f,
                    "the store was written by a newer Pacer (schema {found}, this one reads {supported})"
                )
            }
            Self::RulesChanged => f.write_str("the store's totals need working out again"),
            Self::Invalid(invalid) => write!(f, "refused a fact: {invalid}"),
            Self::Corrupt(what) => write!(f, "the store is damaged: {what}"),
            Self::Failed(error) => error.fmt(f),
        }
    }
}

impl Error for StoreError {}

impl From<Invalid> for StoreError {
    fn from(invalid: Invalid) -> Self {
        Self::Invalid(invalid)
    }
}

/// Who holds the ledger, which tells whoever finds it taken whether waiting
/// makes sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterRole {
    /// Holds it until it exits.
    Daemon,
    /// Lets go as soon as it has caught up.
    Command,
}

/// An open store. Reading needs nothing but this, in any number of processes and
/// threads at once, and is never blocked by the writer.
pub trait Store: Views {
    /// The right to write, or [`StoreError::Busy`] at once when it is taken. It
    /// ends when the ledger is dropped, and must also end when its process dies
    /// in any way at all. Only a writer may bring an older schema up to date.
    fn writer(&self, role: WriterRole) -> StoreResult<Box<dyn Ledger + '_>>;
}

pub trait Ledger {
    /// All of the batch, or on an error none of it: facts, settings, checkpoints
    /// and the totals they change are one commit.
    ///
    /// Two copies of a fact are resolved by [`Fact::merge`], and the requests to
    /// count by [`pacer_domain::settle`], so the order batches arrive in and how
    /// often one is repeated change no answer.
    fn apply(&mut self, batch: Batch, derive: &dyn Deriver) -> StoreResult<ChangeSet>;

    /// Works all derived data out again after the rules changed, at most about
    /// `requests` of them in this call. Answers keep following the old rules
    /// until the call that returns [`Rederive::Done`]. Progress is kept in the
    /// store, so it goes on after a restart.
    fn rederive(&mut self, derive: &dyn Deriver, requests: usize) -> StoreResult<Rederive>;

    /// Where `source` stopped reading. All of them in one call: a source can
    /// have thousands, one for each file.
    fn checkpoints(&self, source: &SourceId) -> StoreResult<Vec<Checkpoint>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rederive {
    More,
    Done,
}

/// What a source read, and where it stopped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Batch {
    pub facts: Vec<Fact>,
    pub settings: Vec<SettingChange>,
    pub checkpoints: Vec<Checkpoint>,
}

/// How far a source has read one thing, such as a file. Only the source knows
/// what `state` means. It belongs to this machine and is never exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub source: SourceId,
    pub item: String,
    /// `None` forgets the item, when its file is gone.
    pub state: Option<Vec<u8>>,
}

/// The rules that turn facts into totals, given to the store so it keeps none of
/// its own. Pure: the same facts always give the same result.
pub trait Deriver {
    /// Different whenever a price or a project rule is, so that a store knows
    /// its totals are out of date.
    fn version(&self) -> u64;

    /// What the request cost at the price in effect when it was made. `None`
    /// when its model has no known price, which is never shown as zero.
    fn cost(&self, request: &Request) -> Option<NanoUsd>;

    /// The project a folder is in. `looks` is everything observed about that
    /// folder on that machine, oldest first, and may be empty. Projects that
    /// turn out to be one, by a rename or the user's word, are folded together
    /// over the answers and not here, so a merge can be undone.
    fn project(&self, writer: &WriterId, folder: &str, looks: &[&FolderObservation]) -> ProjectId;
}

/// Counts the changes to a store. Two equal revisions answer alike.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revision(pub u64);

/// What a change touched, for whoever shows it. Coarse on purpose: a client asks
/// again for what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Topic {
    Usage,
    Limits,
    Sessions,
    Accounts,
    Folders,
    Errors,
    Settings,
}

impl Topic {
    /// What a new or better copy of `fact` can change in the answers. Every store
    /// reports these, so every client hears the same.
    pub fn of(fact: &Fact) -> &'static [Self] {
        match fact {
            Fact::Request(_) | Fact::Total(_) => &[Self::Usage, Self::Sessions],
            Fact::Limit(_) => &[Self::Limits],
            Fact::Session(_) => &[Self::Sessions],
            // Usage moves between projects or accounts when these are learned late.
            Fact::Folder(_) => &[Self::Usage, Self::Sessions, Self::Folders],
            Fact::Account(_) => &[Self::Usage, Self::Sessions, Self::Accounts],
            Fact::Error(_) => &[Self::Errors],
        }
    }
}

/// What one [`Ledger::apply`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    /// Unchanged when the batch held nothing new.
    pub revision: Revision,
    /// Sorted, each once.
    pub topics: Vec<Topic>,
    pub added: usize,
    /// Facts already there, replaced by a better copy.
    pub improved: usize,
    pub unchanged: usize,
}

/// An answer and the revision it was true at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer<T> {
    pub as_of: Revision,
    pub value: T,
}

/// Questions, in the words of the domain. No question takes or returns a query.
pub trait Views: Send + Sync {
    fn revision(&self) -> StoreResult<Revision>;

    /// Sorted by bucket, then by group, what is not known first. Groups with
    /// nothing in them are absent.
    fn usage(&self, query: &UsageQuery) -> StoreResult<Answer<Vec<UsageRow>>>;

    /// The newest reading of each limit from each source, sorted by account,
    /// window and source. `None` asks for every account, and the readings no
    /// account is known for. How old one is, and whether its window has since
    /// reset, is for the caller to weigh.
    fn latest_limits(&self, account: Option<&AccountId>) -> StoreResult<Answer<Vec<LimitReading>>>;

    /// Every reading of one limit from `since` on, oldest first, all sources.
    fn limit_history(
        &self,
        account: &AccountId,
        window: &WindowId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>>;

    /// Sessions that made a request the query matches, the latest first.
    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>>;

    /// The value set at exactly this scope.
    fn setting(&self, key: &str, scope: &SettingScope) -> StoreResult<Option<SettingChange>>;

    /// Facts and settings added or improved after `cursor`, in the order that
    /// happened, for export, backup and following changes. Call again with the
    /// cursor it returns; an empty page is the end. A record improved meanwhile
    /// comes again.
    fn records_after(&self, cursor: Cursor, limit: usize) -> StoreResult<(Vec<Record>, Cursor)>;
}

/// A place in a store's order of changes. Means nothing to another store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cursor(pub u64);

/// How much was used, by when and by what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageQuery {
    pub filter: Filter,
    /// `None` is all of it. [`Zone::slots_of`] gives the slots of a local day.
    pub span: Option<SlotSpan>,
    pub grain: Grain,
    /// Whose days and months.
    pub zone: Zone,
    pub by: Vec<Dim>,
}

/// Only what matches every field that is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub provider: Option<ProviderId>,
    pub account: Option<AccountId>,
    pub project: Option<ProjectId>,
    pub model: Option<ModelId>,
    pub session: Option<SessionId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    Slot,
    Day,
    Month,
    Whole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dim {
    Provider,
    Account,
    Project,
    Model,
    Session,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bucket {
    Slot(Slot),
    Day(Day),
    Month(Month),
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRow {
    pub bucket: Bucket,
    /// One for each of the query's `by`, in its order. `None`: not known, such
    /// as the project of a request no transcript has confirmed yet.
    pub by: Vec<Option<String>>,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionQuery {
    pub filter: Filter,
    pub span: Option<SlotSpan>,
    pub limit: usize,
    /// [`SessionSummary::place`] of the last row of the page before; `None`
    /// starts at the latest session.
    pub after: Option<SessionPlace>,
}

/// Where a session stands in the order [`Views::sessions`] answers in: the latest
/// first, then by provider and id.
pub type SessionPlace = (Reverse<UtcMs>, ProviderId, SessionId);

/// A session, as far as the query's span and filter reach. Its projects, with
/// their shares, are a [`UsageQuery`] by project filtered to the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub provider: ProviderId,
    pub session: SessionId,
    pub name: Option<String>,
    pub first: UtcMs,
    pub last: UtcMs,
    pub usage: Usage,
}

impl SessionSummary {
    pub fn place(&self) -> SessionPlace {
        (
            Reverse(self.last),
            self.provider.clone(),
            self.session.clone(),
        )
    }
}
