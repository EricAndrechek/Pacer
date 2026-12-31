//! The store: facts in, answers out.
//!
//! **Who writes, and for how long.** One [`Ledger`] exists at a time among every
//! process that opens the same store. Whoever wants to catch up takes it, does so, and
//! lets go, a daemon each time there is something new:
//!
//! ```text
//! match store.writer(role) {
//!     Ok(ledger)      => catch up, then drop it
//!     Err(Busy(role)) => someone is taking in the same: wait, for a while
//! }
//! answer from the store
//! ```
//!
//! Where a source stopped reading is asked of the ledger and not of the store,
//! so it is always read after the right to write was taken: of two commands that
//! start together, the second finds nothing left to do.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::path::PathBuf;

use pacer_domain::{
    AccountId, AccountLink, Cost, Day, Fact, FolderObservation, Invalid, LimitId, LimitModel,
    LimitReading, MachineObservation, ModelId, Month, ProjectId, ProviderError, ProviderId, Record,
    Request, SessionId, SettingChange, SettingScope, Slot, SlotSpan, SourceId, StoreFile, Usage,
    UtcMs, WriterId, Zone,
};

use crate::{Gaps, Missed, failed};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// Someone else holds the ledger.
    Busy(WriterRole),
    /// Written by a newer Pacer. Nothing here may guess at its contents.
    NewerSchema { found: u32, supported: u32 },
    /// Written by a Pacer from before the first release. What its facts are missing
    /// cannot be made up, so no later one brings such a store up to date.
    TrialSchema { found: u32 },
    /// The totals follow the rules of a newer Pacer, and this one has others. It would
    /// count everything again by its own, the newer one again by its own, and so on.
    CountedByNewer,
    /// The totals follow other prices or project rules than the ones given. Apply
    /// under those, or run [`Ledger::rederive`] with these until it is done.
    RulesChanged,
    /// A fact in the batch breaks [`Fact::check`]. The whole batch was refused.
    Invalid(Invalid),
    /// The file cannot be trusted.
    Corrupt(&'static str),
    /// There is no room on the disk, or none is left to this user.
    Full,
    /// The file, its folder or the disk can only be read.
    ReadOnly,
    /// Another program has held the file itself for longer than anybody should: a backup, or
    /// somebody's SQL. Every Pacer lets go of it at once, and says [`StoreError::Busy`].
    Locked,
    /// Anything else, about which nobody can do much. `what` was being done, and the code
    /// the system or a library gave for it.
    Failed {
        what: &'static str,
        code: Option<i32>,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy(WriterRole::Daemon) => f.write_str("the daemon is writing to the store"),
            Self::Busy(WriterRole::Command) => {
                f.write_str("another command is writing to the store")
            }
            Self::NewerSchema { .. } => {
                f.write_str("the store was written by a newer Pacer, so update this one")
            }
            Self::TrialSchema { found } => {
                write!(
                    f,
                    "the store is of a trial version of Pacer (schema {found})"
                )
            }
            Self::CountedByNewer => f.write_str(
                "this Pacer is older than the one that keeps the history here, so update it",
            ),
            Self::RulesChanged => f.write_str("the store's totals need working out again"),
            Self::Invalid(invalid) => write!(f, "refused a fact: {invalid}"),
            Self::Corrupt(what) => write!(f, "the store is damaged: {what}"),
            Self::Full => f.write_str("the disk is full"),
            Self::ReadOnly => f.write_str("Pacer may not write to its folder"),
            Self::Locked => f.write_str("another program keeps the store locked"),
            Self::Failed { what, code } => failed(f, what, *code),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<Invalid> for StoreError {
    fn from(invalid: Invalid) -> Self {
        Self::Invalid(invalid)
    }
}

/// Who holds the ledger, for whoever finds it taken. Either lets go as soon as it has
/// caught up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterRole {
    /// Takes it again and again. Only the first time is long, with a long history.
    Daemon,
    Command,
}

/// An open store. Reading needs nothing but this, in any number of processes and
/// threads at once, and is never blocked by the writer.
pub trait Store: Views {
    /// The random id made with this store, which every fact from its machine
    /// carries as `writer`.
    fn id(&self) -> &WriterId;

    /// What tells the file it is in from a copy, as both have the same id. `None` for one
    /// that is in no file.
    fn file(&self) -> Option<StoreFile>;

    /// The right to write, or [`StoreError::Busy`] at once when it is taken. It
    /// ends when the ledger is dropped, and must also end when its process dies
    /// in any way at all. Only a writer may bring an older schema up to date.
    fn writer(&self, role: WriterRole) -> StoreResult<Box<dyn Ledger + '_>>;
}

pub trait Ledger: Send {
    /// All of the batch, or on an error none of it: facts, settings, checkpoints, gaps
    /// and the totals they change are one commit.
    ///
    /// Two copies of a fact are resolved by [`Fact::merge`], and the requests to
    /// count by [`pacer_domain::settle`], so the order batches arrive in and how
    /// often one is repeated change no answer.
    ///
    /// `derive` must be the rules the totals follow, or nothing is applied and the
    /// answer is [`StoreError::RulesChanged`]. A price for a model this store has
    /// never held is no such difference.
    fn apply(&mut self, batch: Batch, derive: &dyn Deriver) -> StoreResult<ChangeSet>;

    /// Tells the store what the machine's clock says, before anything is stored that was
    /// heard since the last time.
    ///
    /// What this machine said and what came in before, and yet is dated after `now`, was
    /// dated by a clock that was ahead. From here on it counts as said right after the
    /// things that came in before it, so it does not become the newest when its date is
    /// reached: [`pacer_domain::put_back`]. That goes for readings of limits and for what
    /// links an account. Of a login that got such a link nobody is known from there on, which
    /// is a fact of its own: [`pacer_domain::nobody_after`]. The facts stay as they were heard and are exported so; the
    /// answers to questions have the date they count from. What other machines said is left
    /// alone: when it came in says nothing.
    fn clock_says(&mut self, now: UtcMs, derive: &dyn Deriver) -> StoreResult<ChangeSet>;

    /// Moves the totals to the rules given, at most about `requests` requests in
    /// this call. Only what changed is done again: the requests of a model whose
    /// [`Deriver::cost_version`] is another, and every project when
    /// [`Deriver::project_version`] is.
    ///
    /// Until the call that returns [`Rederive::Done`], answers follow the old
    /// rules, and [`Ledger::apply`] goes on working with the old ones; what it
    /// stores meanwhile is included. After that call it takes only the new ones. A
    /// daemon that gets new prices keeps both until then. A process that starts
    /// with new rules has only those, so it finishes this before it applies.
    ///
    /// Progress is kept in the store and goes on after a restart. Called with yet
    /// other rules, it starts again for those.
    ///
    /// [`StoreError::CountedByNewer`] when other rules are those of a newer Pacer: of two
    /// versions at one store the older gives way, and stores nothing from then on.
    fn rederive(&mut self, derive: &dyn Deriver, requests: usize) -> StoreResult<Rederive>;

    /// Where `source` stopped reading: everywhere, or with `changed` only at those
    /// paths and below them. Both are what [`crate::UsageSource::catch_up`] takes.
    fn checkpoints(
        &self,
        source: &SourceId,
        changed: Option<&[PathBuf]>,
    ) -> StoreResult<Vec<Checkpoint>>;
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
    /// What else there is of those things and is in no total.
    pub gaps: Vec<Gaps>,
    /// Nothing else has it once it is stored, so storing it waits until not even a power
    /// cut can take it back. That takes the disk some milliseconds. What can be read again
    /// does not need it: the checkpoints are lost together with the facts.
    pub only_copy: bool,
    /// How far the source is with what it has to read, for whoever waits. Not stored.
    pub portion: Option<Portion>,
}

/// Files of which a source read what is new.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Portion {
    /// Those that it finished since it gave the last batch.
    pub files: usize,
    /// All that had something new when it began.
    pub of: usize,
}

/// How far a source has read one thing, such as a file. Only the source knows
/// what `state` means. It belongs to this machine and is never exported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub source: SourceId,
    /// For a file its path, so that a change to it finds where reading stopped.
    pub item: String,
    /// `None` forgets the item, when its file is gone.
    pub state: Option<Vec<u8>>,
}

/// The rules that turn facts into totals, given to the store so it keeps none of
/// its own. Pure: the same facts always give the same result.
///
/// A store remembers the versions its totals follow: one for each model it holds
/// requests of, and one for the projects. A new price list then costs only the
/// requests of the models whose price it changes.
pub trait Deriver {
    /// Different whenever any cost this gives for requests of `model` is.
    fn cost_version(&self, provider: &ProviderId, model: &ModelId) -> u64;

    /// Different whenever [`Deriver::projects`] answers differently.
    fn project_version(&self) -> u64;

    /// What the request cost at the price in effect when it was made. `None`
    /// when its model is unknown or has no known price, which is never shown as
    /// zero.
    fn cost(&self, request: &Request) -> Option<Cost>;

    /// The projects a folder was in, each with the time from which on it was. The
    /// first time is the beginning of time, and they are in order, so a request has
    /// the last one that had begun when it was made. `looks` is everything observed
    /// about that folder on that machine, oldest first, and may be empty. Projects
    /// that turn out to be one, by a rename or the user's word, are folded together
    /// over the answers and not here, so a merge can be undone.
    ///
    /// For a request that several machines have, `writer` is the first of
    /// [`Request::writers`] that found the folder there, else the first of all: a
    /// history copied to a new machine names folders that are gone on it.
    fn projects(
        &self,
        writer: &WriterId,
        folder: &str,
        looks: &[&FolderObservation],
    ) -> Vec<(UtcMs, ProjectId)>;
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
    Machines,
    Settings,
    /// What was written and could not be read ([`Gaps`]).
    Gaps,
}

impl Topic {
    /// What a new or better copy of `fact` can change in the answers. Every store
    /// reports these, so every client hears the same.
    pub fn of(fact: &Fact) -> &'static [Self] {
        match fact {
            // A request can name a folder nobody has looked at yet.
            Fact::Request(_) => &[Self::Usage, Self::Sessions, Self::Folders],
            Fact::Total(_) => &[Self::Usage, Self::Sessions],
            Fact::Limit(_) => &[Self::Limits],
            Fact::Session(_) => &[Self::Sessions],
            // Usage moves between projects or accounts when these are learned
            // late, and a reading finds its account.
            Fact::Folder(_) => &[Self::Usage, Self::Sessions, Self::Folders],
            Fact::Account(_) => &[Self::Usage, Self::Limits, Self::Sessions, Self::Accounts],
            Fact::Error(_) => &[Self::Errors],
            Fact::Machine(_) => &[Self::Machines],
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
    /// How far back that reaches, where a store can tell.
    pub reach: Reached,
}

/// How far back what one [`Ledger::apply`] stored reaches: the earliest moment of each, or one
/// before it where a store cannot tell exactly, and `None` where there is nothing of it. So
/// whoever keeps something worked out from all of history reads again from there, and not from
/// the beginning: an account's link is learned every time a session starts, and nearly always
/// moves nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reached {
    /// The earliest request that was stored as new or better, by the time of any of its copies
    /// and of what is counted of them.
    pub stored: Option<UtcMs>,
    /// The earliest request that counts for another account now, after an account's link.
    pub moved: Option<UtcMs>,
    /// The earliest reading of a limit that is another account's now, after an account's link.
    pub reread: Option<UtcMs>,
}

impl Reached {
    /// Everything, where nothing is known of how far a change reaches.
    pub const ALL: Self = Self {
        stored: Some(UtcMs(i64::MIN)),
        moved: Some(UtcMs(i64::MIN)),
        reread: Some(UtcMs(i64::MIN)),
    };

    pub fn stored(&mut self, at: UtcMs) {
        self.stored = Some(self.stored.map_or(at, |was| was.min(at)));
    }

    pub fn moved(&mut self, at: UtcMs) {
        self.moved = Some(self.moved.map_or(at, |was| was.min(at)));
    }

    pub fn reread(&mut self, at: UtcMs) {
        self.reread = Some(self.reread.map_or(at, |was| was.min(at)));
    }

    /// Both together.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        let first = |a: Option<UtcMs>, b: Option<UtcMs>| a.into_iter().chain(b).min();
        Self {
            stored: first(self.stored, other.stored),
            moved: first(self.moved, other.moved),
            reread: first(self.reread, other.reread),
        }
    }
}

/// An answer and the revision it was true at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer<T> {
    pub as_of: Revision,
    pub value: T,
}

/// Questions, in the words of the domain. No question takes or returns a query.
///
/// A list of facts is sorted by time, the oldest first, and then by key.
pub trait Views: Send + Sync {
    fn revision(&self) -> StoreResult<Revision>;

    /// Sorted by bucket, then by group, what is not known first. Groups with
    /// nothing in them are absent.
    fn usage(&self, query: &UsageQuery) -> StoreResult<Answer<Vec<UsageRow>>>;

    /// The newest reading of each limit from each source up to `until`, sorted by
    /// [`LimitReading::series`]. `until` is the caller's clock: a reading dated
    /// later is from a machine whose clock is wrong, and would otherwise hide every
    /// true one until that time comes. `None` asks for every account, and the
    /// readings no account is known for. How old one is, and whether its window has
    /// since reset, is for the caller to weigh.
    ///
    /// Here and in [`Views::limit_history`], each reading has the account it is now
    /// known to belong to, and is there once: [`pacer_domain::settle_limits`], given
    /// those stored in the stretch of time asked for.
    fn latest_limits(
        &self,
        account: Option<&AccountId>,
        until: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>>;

    /// The last reading of each window that has not reset at `now`, of each limit from each
    /// source, sorted by [`LimitReading::series`] and then by when they end. More than the
    /// newest, as a session can be on another login since: what it said of the one before
    /// may be the last that anyone knows of that. Ends that are nearest to one minute are
    /// one window's ([`UtcMs::nearest_minute`]): servers give the same moment a little
    /// differently each time.
    fn open_limits(&self, now: UtcMs) -> StoreResult<Answer<Vec<LimitReading>>>;

    /// How full each limit was in those of its windows that ended in this stretch of time,
    /// sorted by limit and then by end: the highest that any source ever said, also in a copy
    /// that a better one replaces elsewhere. A window that nobody said a share of is absent.
    /// Ends are one as in [`Views::open_limits`], and each is said as that minute.
    fn ended_limits(&self, ended: Range<UtcMs>) -> StoreResult<Answer<Vec<EndedLimit>>>;

    /// Every reading of one limit from `since` on, from all sources. When `limit`
    /// has no account, those no account is known for: they may be about several,
    /// which their session and login tell apart.
    fn limit_history(
        &self,
        limit: &LimitId,
        since: UtcMs,
    ) -> StoreResult<Answer<Vec<LimitReading>>>;

    /// [`Views::limit_history`] of what was heard in this stretch of time, in pages of about
    /// `most`, so that nobody has to hold years of it. Copies of a reading are of one minute,
    /// which a page never ends in the middle of: it holds all of them, settled as in one read,
    /// and `more_from` is the beginning of the minute that the next page begins with. So pages
    /// that follow each other give, one after the other, what one read of all of them gives,
    /// where the stretch begins and ends with a minute ([`pacer_domain::LIMIT_BUCKET_MS`]).
    fn limit_page(
        &self,
        limit: &LimitId,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>>;

    /// What was said in this stretch of time of every limit of `account`, or with `None` of
    /// those no account is known for: the oldest first. A long stretch comes in pages of
    /// about `most`, so that nobody has to hold all of it.
    fn readings(
        &self,
        account: Option<&AccountId>,
        time: Range<UtcMs>,
        most: usize,
    ) -> StoreResult<Answer<Readings>>;

    /// The requests that are counted and were made in this stretch of time, the oldest first:
    /// each as [`pacer_domain::settle`] makes it of its copies, with the account it counts for
    /// now. What a live estimate adds up, priced by whoever asks. A long stretch comes in pages
    /// of about `most`, which never end within a quarter hour ([`pacer_domain::SLOT_MS`]), so
    /// that pages that follow each other give what one read of all of them gives.
    fn counted(&self, time: Range<UtcMs>, most: usize) -> StoreResult<Answer<CountedPage>>;

    /// Sessions that made a request the query matches, the latest first.
    fn sessions(&self, query: &SessionQuery) -> StoreResult<Answer<Vec<SessionSummary>>>;

    /// What the own thread of a session asked last, in the quarter hours up to that of `until`.
    /// Its helpers ask in its name too, and `marks` are what tells their requests: any of them.
    ///
    /// Only requests count whose model and project are known, and of an answer that took several
    /// calls the last. The newest of them that is no helper's tells, if it is from a transcript
    /// ([`pacer_domain::TRANSCRIPT`]): nothing else is sure to have the marks. Helpers can have
    /// asked thousands of times since, so this goes back a quarter hour at a time, and no further
    /// than [`MOST_OF_HELPERS`] requests.
    fn last_own_request(
        &self,
        agent: &ProviderId,
        session: &SessionId,
        until: UtcMs,
        marks: &[Mark],
    ) -> StoreResult<Answer<OwnRequest>>;

    /// The folder of the first counted request of a session that says one: where it began,
    /// whatever folder a command of its went to later.
    fn began_in(
        &self,
        agent: &ProviderId,
        session: &SessionId,
    ) -> StoreResult<Answer<Option<String>>>;

    /// Every model that a reading ever told a numbered limit's number with, sorted. Also of
    /// readings that a better copy has replaced.
    fn limit_models(&self) -> StoreResult<Answer<Vec<LimitModel>>>;
    /// Every link, for [`pacer_domain::AccountLinks::new`].
    fn account_links(&self) -> StoreResult<Answer<Vec<AccountLink>>>;

    /// Every folder that was looked at or that a request names, sorted by machine
    /// and then by folder.
    fn folders(&self) -> StoreResult<Answer<Vec<FolderLooks>>>;

    /// What every machine was like, each change. A machine's last one is now.
    fn machines(&self) -> StoreResult<Answer<Vec<MachineObservation>>>;

    /// What was refused or failed since `since`, each once: [`pacer_domain::settle_errors`].
    fn errors(&self, since: UtcMs) -> StoreResult<Answer<Vec<ProviderError>>>;

    /// What was written and is in no total, sorted, with the lines of all things that are
    /// alike in one.
    fn gaps(&self) -> StoreResult<Answer<Vec<Missed>>>;

    /// The value set at exactly this scope.
    fn setting(&self, key: &str, scope: &SettingScope) -> StoreResult<Option<SettingChange>>;

    /// The change that stands of every setting at every scope, sorted by
    /// [`SettingChange::slot`]. One that was removed is among them, without a value.
    fn settings(&self) -> StoreResult<Answer<Vec<SettingChange>>>;

    /// Facts and settings added or improved after `cursor`, in the order that
    /// happened, for export, backup and following changes. Call again with the
    /// cursor it returns; an empty page is the end. A record improved meanwhile
    /// comes again.
    fn records_after(&self, cursor: Cursor, limit: usize) -> StoreResult<(Vec<Record>, Cursor)>;
}

/// A field that an agent's requests have when it was not the session's own thread that asked, by
/// its name in [`pacer_domain::Extras`] and its value. Only the agent's crate knows what they are.
pub type Mark = (&'static str, serde_json::Value);

/// How many requests [`Views::last_own_request`] goes through at most.
pub const MOST_OF_HELPERS: usize = 8_192;

/// What [`Views::last_own_request`] says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnRequest {
    Last {
        model: ModelId,
        at: UtcMs,
    },
    /// There is none, or nobody can say whose the last one was.
    Unknown,
    /// All that it went through were helpers', and there are more.
    Further,
}

/// A window of a limit that is over.
#[derive(Debug, Clone, PartialEq)]
pub struct EndedLimit {
    pub limit: LimitId,
    pub ended: UtcMs,
    /// As [`pacer_domain::Amount::used_fraction`].
    pub highest: f64,
}

/// A page of [`Views::readings`] or [`Views::limit_page`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    pub readings: Vec<LimitReading>,
    /// Where the next page begins, if there is one. Copies of one reading are of one minute,
    /// which a page never ends in the middle of.
    pub more_from: Option<UtcMs>,
}

/// A page of [`Views::counted`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CountedPage {
    pub requests: Vec<CountedRequest>,
    /// Where the next page begins, if there is one: the beginning of a quarter hour.
    pub more_from: Option<UtcMs>,
}

/// A request that is counted.
#[derive(Debug, Clone, PartialEq)]
pub struct CountedRequest {
    /// The account it counts for now: `None` where none is known.
    pub account: Option<AccountId>,
    pub request: Request,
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
    /// Projects that turned out to be one: what the first of two used is counted as the
    /// second's. Not after the answer, as a session can have been in both.
    /// [`Filter::projects`] goes by the names before that.
    pub folded: BTreeMap<ProjectId, ProjectId>,
}

impl Default for UsageQuery {
    /// Everything, as one sum.
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            span: None,
            grain: Grain::Whole,
            zone: Zone::utc(),
            by: vec![],
            folded: BTreeMap::new(),
        }
    }
}

/// Only what matches every field that is set: any one of its ids, and nothing at
/// all when it has none. Several, because projects that turned out to be one are
/// folded together over the answers, and their sessions are still one list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub providers: Option<BTreeSet<ProviderId>>,
    pub accounts: Option<BTreeSet<AccountId>>,
    pub projects: Option<BTreeSet<ProjectId>>,
    pub models: Option<BTreeSet<ModelId>>,
    pub sessions: Option<BTreeSet<SessionId>>,
    /// As the agent wrote them, on whichever machine.
    pub folders: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grain {
    Slot,
    /// [`Zone::hour_of`].
    Hour,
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
    /// The one a request was made in, exactly: not those within it.
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bucket {
    Slot(Slot),
    /// The one it begins with.
    Hour(Slot),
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
    /// When the first and the last of it were.
    pub first: UtcMs,
    pub last: UtcMs,
    /// How many sessions made it. They cannot be added up from row to row: one can be in
    /// several.
    pub sessions: u64,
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

/// A folder on one machine, and what was observed about it.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderLooks {
    pub writer: WriterId,
    pub folder: String,
    /// The oldest first. Empty when a request names the folder and nobody has
    /// looked at it yet.
    pub looks: Vec<FolderObservation>,
}

/// A session, as far as the query's span and filter reach. What it used, and in which
/// projects, is a [`UsageQuery`] filtered to the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub provider: ProviderId,
    pub session: SessionId,
    pub name: Option<String>,
    /// The version of the agent that made the last of these requests, if that says it.
    pub client: Option<String>,
    pub first: UtcMs,
    pub last: UtcMs,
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
