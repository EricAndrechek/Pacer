//! Taking in what is new.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pacer_domain::{Fact, ProviderId, SessionEventKind, SessionId, SourceId, UtcMs};
use pacer_ports::{
    Batch, ChangeSet, Clock, Deriver, Folders, Host, Ledger, Pass, Portion, Provider, Rederive,
    Revision, SourceError, Stop, Store, StoreError, StoreResult, Topic, UsageSource, Wake,
    WriterRole,
};

use crate::folders::Looked;
use crate::machine::AskedHost;

/// How often to ask again for a ledger that another command holds.
const ASK_AGAIN: Duration = Duration::from_millis(50);

/// How many requests to count anew in one step: a fraction of a second. Others can
/// read between two steps, and a command that is killed loses one.
const COUNT_ANEW: usize = 50_000;

/// From so many facts and checkpoints on, a batch is part of a long history, as in a first
/// read-in: a source hands those over a few thousand at a time. What agents do while Pacer
/// watches comes by the few, and is stored as it comes.
const PART_OF_MUCH: usize = 500;

/// Batches of a long history are stored together until they hold this many facts. Each
/// commit writes every page it changed, and requests are filed by a hash, so a batch of
/// 2,000 changes a leaf of each such index for nearly every request: a first read-in wrote
/// 34 times the store it made. Together they change each leaf once. Held in memory until
/// then; a stop stores them first.
const TOGETHER: usize = 50_000;

/// For work that nobody ends early.
pub static NEVER: AtomicBool = AtomicBool::new(false);

/// What the work is done with. Whoever goes on working keeps one: it remembers which
/// folders it has looked at.
pub struct Engine<'a> {
    pub store: &'a dyn Store,
    pub rules: &'a dyn Deriver,
    pub clock: &'a dyn Clock,
    pub folders: &'a dyn Folders,
    /// What this machine is like, if anybody can say.
    pub host: Option<&'a dyn Host>,
    pub(crate) looked: Looked,
    pub(crate) asked_host: AskedHost,
}

impl<'a> Engine<'a> {
    pub fn new(
        store: &'a dyn Store,
        rules: &'a dyn Deriver,
        clock: &'a dyn Clock,
        folders: &'a dyn Folders,
    ) -> Self {
        Self {
            store,
            rules,
            clock,
            folders,
            host: None,
            looked: Looked::default(),
            asked_host: AskedHost::default(),
        }
    }

    /// Also writes down what the machine is like, when that changes.
    #[must_use]
    pub fn on(self, host: &'a dyn Host) -> Self {
        Self {
            host: Some(host),
            ..self
        }
    }
}

/// How much of it a question is worth.
pub struct Work<'a> {
    /// The agents to read, each with only the sources the question needs: whoever
    /// asks about limits does not wait for transcripts.
    pub agents: &'a [Provider],
    /// Who writes: with a daemon at it, a command answers from what there is.
    pub writer: WriterRole,
    /// What a watcher reported. Each source is given what is in the folders it
    /// watches, and left out when nothing is. `None` is everything.
    pub changed: Option<&'a [PathBuf]>,
    /// What agents sent by themselves. It is stored first, or, where nobody can be waiting for
    /// it ([`cannot_wait`]), with the first few things that changed. Until that is said to have
    /// worked whoever gives it keeps it. To store it twice changes nothing.
    pub pushed: &'a [Batch],
    /// How long to wait for another process that is catching up. It does the same
    /// work, so waiting is the shorter way, up to a point.
    pub patience: Duration,
    /// How long to look at folders. What is not done by then is left for the next
    /// time, and [`Freshness::folders_left`] says how much.
    pub looking: Duration,
    /// Set to end at the next chance, with what was stored until then.
    pub stopping: &'a AtomicBool,
}

impl Work<'_> {
    fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }
}

/// Whether somebody may wait for one of these: a reading of a limit, and whose login is where.
/// The gate reads them from the store, and does not hurry whoever takes things in. They come
/// once a minute or so for each login.
pub fn cannot_wait(facts: &[Fact]) -> bool {
    let waited_for = |fact: &Fact| matches!(fact, Fact::Limit(_) | Fact::Account(_));
    facts.iter().any(waited_for)
}

/// For whoever waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// For another process that takes in the same.
    Waiting,
    /// The prices or the project rules changed since the totals were made.
    CountingAnew,
    /// This many requests were read so far, and of these files of one source so many.
    Reading {
        requests: usize,
        files: Option<Portion>,
    },
    /// This many folders are to be looked at.
    Looking { folders: usize },
}

/// How far an answer can be trusted to have everything in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    pub state: State,
    /// What became of each source that was read.
    pub sources: Vec<SourceReport>,
    /// Folders nobody has looked at yet. Until then their projects go by their
    /// paths.
    pub folders_left: usize,
    pub news: News,
}

/// What the store has now that it did not have before, for whoever keeps answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct News {
    /// The store before and after. When it was another one before than after the last
    /// news, some other process wrote to it, and nothing here tells what.
    pub from: Revision,
    pub to: Revision,
    /// What answers may be different about. Empty when nothing was new.
    pub topics: BTreeSet<Topic>,
    /// The earliest use that was added or is counted anew.
    pub oldest: Option<UtcMs>,
    /// The earliest use that is another account's now, after an account's link: `None` where
    /// a link moved none, as nearly every one does.
    pub moved: Option<UtcMs>,
    /// The earliest reading of a limit that is another account's now, after an account's link.
    pub reread: Option<UtcMs>,
    /// The earliest end of a window that a new reading of a limit is of.
    pub ends: Option<UtcMs>,
    /// When the earliest new reading of a limit was read. One can come hours after that, from
    /// another computer.
    pub read: Option<UtcMs>,
    /// How many folders were found otherwise than at the last look of them: projects may have
    /// other names now.
    pub looked: usize,
}

/// How far back some change reaches. `None` where it is about nothing of that.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Reach {
    /// The first use.
    pub used: Option<UtcMs>,
    /// The first end of a limit's window.
    pub ends: Option<UtcMs>,
    /// The first reading of a limit.
    pub read: Option<UtcMs>,
    /// The first use that a total is of: no store says which of these it stored.
    totals: Option<UtcMs>,
}

impl Reach {
    fn add(&mut self, used: Option<UtcMs>, ends: Option<UtcMs>, read: Option<UtcMs>) {
        self.used = self.used.into_iter().chain(used).min();
        self.ends = self.ends.into_iter().chain(ends).min();
        self.read = self.read.into_iter().chain(read).min();
    }

    /// Of a batch, as far as `changes` stored anything of it as new or better. What was read
    /// again and found as it was, as when a transcript is read from its start once more,
    /// changes no day: told as news, it would have every day before worked out again. So the
    /// requests reach only as far back as the store says those it stored do
    /// ([`pacer_ports::Reached::stored`]): a session that is taken up again writes its old
    /// turns once more beside the new one.
    fn if_stored(self, changes: &ChangeSet) -> Self {
        match changes.added + changes.improved {
            0 => Self::default(),
            _ => Self {
                used: self.totals.into_iter().chain(changes.reach.stored).min(),
                ..self
            },
        }
    }
}

impl News {
    pub(crate) fn add(&mut self, changes: &ChangeSet, to: Reach) {
        self.topics.extend(&changes.topics);
        self.oldest = self.oldest.into_iter().chain(to.used).min();
        self.moved = self.moved.into_iter().chain(changes.reach.moved).min();
        self.reread = self.reread.into_iter().chain(changes.reach.reread).min();
        self.ends = self.ends.into_iter().chain(to.ends).min();
        self.read = self.read.into_iter().chain(to.read).min();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// All that could be read was taken in.
    CaughtUp,
    /// A daemon was still at it when the patience ran out, as with a long history that
    /// it reads for the first time.
    Daemon,
    /// Another command was.
    OtherCommand,
    /// The store took nothing, or not all of it.
    NotStored(StoreError),
    /// [`Work::stopping`] was set.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReport {
    pub provider: ProviderId,
    pub source: SourceId,
    pub outcome: Result<Pass, SourceError>,
}

/// The folders that facts of this pass name.
#[derive(Default)]
pub(crate) struct Named {
    pub folders: BTreeMap<String, InUse>,
    begun: HashSet<SessionId>,
}

pub(crate) struct InUse {
    /// When the newest request there was, or the session began.
    pub newest: UtcMs,
    /// By a session that began in this pass. Since the last look the folder can have
    /// been cleared and used for something else.
    pub anew: bool,
}

impl Named {
    fn add(&mut self, folder: &str, at: UtcMs, anew: bool) {
        match self.folders.get_mut(folder) {
            Some(known) => {
                known.newest = known.newest.max(at);
                known.anew |= anew;
            }
            None => {
                let known = InUse { newest: at, anew };
                self.folders.insert(folder.to_owned(), known);
            }
        }
    }
}

impl Engine<'_> {
    /// Takes in what is new, unless somebody else does. Never an error: whatever
    /// goes wrong here, the store still answers from what it has, and the answer
    /// has to say what it may be missing.
    pub fn catch_up(&self, work: &Work, progress: &mut dyn FnMut(Progress)) -> Freshness {
        // Before the ledger is asked for: a catch-up that is turned away has to say where the
        // store stands, "nothing new at revision R". News from 0 to 0 would send a hub that
        // keeps answers back to revision 0, and read as another process's write.
        let found = self.store.revision();
        let at = found.as_ref().map_or(Revision::default(), |at| *at);
        let mut fresh = Freshness {
            state: State::CaughtUp,
            sources: Vec::new(),
            folders_left: 0,
            news: News {
                from: at,
                to: at,
                ..News::default()
            },
        };
        let ledger = self.take_ledger(work.writer, work.patience, work.stopping, progress);
        let done = found.and(ledger).and_then(|mut ledger| {
            // Nobody else writes from here on.
            fresh.news.from = self.store.revision()?;
            let done = self.take_in(ledger.as_mut(), work, progress, &mut fresh);
            fresh.news.to = self.store.revision()?;
            done
        });
        if let Err(error) = done {
            fresh.state = match error {
                StoreError::Busy(WriterRole::Daemon) => State::Daemon,
                StoreError::Busy(WriterRole::Command) => State::OtherCommand,
                error => State::NotStored(error),
            };
        }
        fresh
    }

    pub(crate) fn take_ledger(
        &self,
        writer: WriterRole,
        patience: Duration,
        stopping: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> StoreResult<Box<dyn Ledger + '_>> {
        // Counted and not timed, so that a clock set back cannot make it longer.
        let mut left = patience.as_millis() / ASK_AGAIN.as_millis();
        loop {
            match self.store.writer(writer) {
                Err(StoreError::Busy(_)) if left > 0 && !stopping.load(Ordering::Relaxed) => {
                    progress(Progress::Waiting);
                    self.clock.sleep(ASK_AGAIN);
                    left -= 1;
                }
                answer => return answer,
            }
        }
    }

    /// Has the totals follow these rules. `false` when it was stopped before they do.
    pub(crate) fn count_anew(
        &self,
        ledger: &mut dyn Ledger,
        stopping: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
        news: &mut News,
    ) -> StoreResult<bool> {
        let mut finished = true;
        while ledger.rederive(self.rules, COUNT_ANEW)? == Rederive::More {
            progress(Progress::CountingAnew);
            if stopping.load(Ordering::Relaxed) {
                finished = false;
                break;
            }
        }
        // Also when stopped: what was counted anew until then is told. The pass that goes on
        // finds nothing left to count and tells nothing, so whoever keeps answers would keep
        // the old ones.
        if self.store.revision()? != news.from {
            // All of it may be about other money and other projects now.
            news.topics.extend([Topic::Usage, Topic::Sessions]);
            news.oldest = Some(UtcMs(i64::MIN));
        }
        Ok(finished)
    }

    fn take_in(
        &self,
        ledger: &mut dyn Ledger,
        work: &Work,
        progress: &mut dyn FnMut(Progress),
        fresh: &mut Freshness,
    ) -> StoreResult<()> {
        // First, because a store takes nothing while its totals follow other rules.
        if !self.count_anew(ledger, work.stopping, progress, &mut fresh.news)? {
            fresh.state = State::Stopped;
            return Ok(());
        }
        // Before anything new is stored: what came in until now, and is dated after it, was
        // dated by a clock that was ahead.
        let moved = ledger.clock_says(self.clock.now(), self.rules)?;
        // Requests may be another account's now, of any day.
        let all = |topic| moved.topics.contains(&topic).then_some(UtcMs(i64::MIN));
        let (used, ends) = (all(Topic::Usage), all(Topic::Limits));
        fresh.news.add(
            &moved,
            Reach {
                used,
                ends,
                read: ends,
                ..Reach::default()
            },
        );
        self.note_machine(ledger, &mut fresh.news)?;
        let mut named = Named::default();
        // Nearly all that agents send is in their transcripts as well, and is read there a few
        // milliseconds later: the same rows of the same pages, which are written once like this.
        let mut pushed = Together::default();
        for batch in work.pushed {
            let noted = note(&batch.facts, &mut named);
            pushed.add(batch.clone(), noted.reach);
        }
        // Not where it would wait for too long: a look at everything takes longer, what the
        // gate reads from the store has to be there, and who ends is not sent it again.
        let sent = &pushed.batch.facts;
        let is_first = work.changed.is_none() || work.is_stopping() || cannot_wait(sent);
        if is_first && let Some((batch, reach)) = pushed.take() {
            self.put(ledger, batch, reach, &mut fresh.news)?;
        }
        let mut requests = 0;
        let mut stored = Ok(());
        for agent in work.agents {
            for source in &agent.sources {
                let changed = work.changed.map(|changed| inside(source.as_ref(), changed));
                let changed = changed.as_deref();
                if changed.is_some_and(<[PathBuf]>::is_empty) {
                    continue;
                }
                let from = ledger.checkpoints(&source.id(), changed)?;
                let mut finished = 0;
                let mut together = Together::default();
                let mut outcome = source.catch_up(changed, &from, &mut |batch| {
                    if work.is_stopping() {
                        return Err(Stop);
                    }
                    let noted = note(&batch.facts, &mut named);
                    requests += noted.requests;
                    let files = batch.portion.map(|portion| {
                        finished += portion.files;
                        Portion {
                            files: finished,
                            ..portion
                        }
                    });
                    progress(Progress::Reading { requests, files });
                    // Whoever hears how far it is may stop it there.
                    if work.is_stopping() {
                        return Err(Stop);
                    }
                    let mut put = |(batch, reach): (Batch, Reach)| {
                        let put = self.put(ledger, batch, reach, &mut fresh.news);
                        put.map_err(|error| {
                            stored = Err(error);
                            Stop
                        })
                    };
                    if pushed.batches > 0 && Together::may_join(&batch) {
                        pushed.add(batch, noted.reach);
                        return pushed.take().map_or(Ok(()), put);
                    }
                    pushed.take().map_or(Ok(()), &mut put)?;
                    if !Together::can_wait(&batch) {
                        // What waits was read first.
                        together.take().map_or(Ok(()), &mut put)?;
                        return put((batch, noted.reach));
                    }
                    together.add(batch, noted.reach);
                    match together.batch.facts.len() >= TOGETHER {
                        true => together.take().map_or(Ok(()), put),
                        false => Ok(()),
                    }
                });
                // Also when it was stopped or failed: what it read is stored, as it would be
                // batch by batch. Not what came after something the store refused.
                if let Some((batch, reach)) = together.take()
                    && stored.is_ok()
                    && let Err(error) = self.put(ledger, batch, reach, &mut fresh.news)
                {
                    stored = Err(error);
                    outcome = outcome.and(Err(SourceError::Stopped));
                }
                fresh.sources.push(SourceReport {
                    provider: agent.id.clone(),
                    source: source.id(),
                    outcome,
                });
            }
        }
        stored?;
        // Also when it was stopped: nobody else has it.
        if let Some((batch, reach)) = pushed.take() {
            self.put(ledger, batch, reach, &mut fresh.news)?;
        }
        if work.is_stopping() {
            fresh.state = State::Stopped;
            return Ok(());
        }
        if let Some(agent) = work.agents.first() {
            fresh.folders_left = self.look_at_folders(
                ledger,
                &agent.id,
                named,
                work.looking,
                progress,
                &mut fresh.news,
            )?;
        }
        Ok(())
    }

    /// Stores a batch, and adds to the news what that changed.
    fn put(
        &self,
        ledger: &mut dyn Ledger,
        batch: Batch,
        reach: Reach,
        news: &mut News,
    ) -> StoreResult<()> {
        let changes = ledger.apply(batch, self.rules)?;
        news.add(&changes, reach.if_stored(&changes));
        Ok(())
    }
}

/// Batches that are stored together: those of a long history ([`TOGETHER`]), and what agents
/// sent with what was read.
#[derive(Default)]
struct Together {
    batch: Batch,
    reach: Reach,
    /// How many are in `batch`.
    batches: usize,
}

impl Together {
    /// Whether `batch` may wait for others. What is the only copy is stored as it comes, as
    /// whoever gave it may delete it then; so are settings, and what agents do while Pacer
    /// watches: somebody may wait for that.
    fn can_wait(batch: &Batch) -> bool {
        !batch.only_copy && batch.settings.is_empty() && Self::size(batch) >= PART_OF_MUCH
    }

    /// Whether what agents sent goes in with `batch`: not with a part of a long history, and not
    /// with what the store refuses, which would have it refused too.
    fn may_join(batch: &Batch) -> bool {
        Self::size(batch) < PART_OF_MUCH
            && batch.facts.iter().all(|fact| fact.check().is_ok())
            && batch.settings.iter().all(|it| it.check().is_ok())
    }

    fn size(batch: &Batch) -> usize {
        batch.facts.len() + batch.checkpoints.len()
    }

    /// In the order they came: of two checkpoints or gaps of one thing the later one holds,
    /// as it would one commit later. Facts are in any order ([`Ledger::apply`]).
    fn add(&mut self, batch: Batch, reach: Reach) {
        let Batch {
            facts,
            settings,
            checkpoints,
            gaps,
            only_copy,
            // Not stored.
            portion: _,
        } = batch;
        self.batch.facts.extend(facts);
        self.batch.settings.extend(settings);
        self.batch.checkpoints.extend(checkpoints);
        self.batch.gaps.extend(gaps);
        // With one that nothing else has, all of it waits for the disk.
        self.batch.only_copy |= only_copy;
        self.reach.add(reach.used, reach.ends, reach.read);
        self.reach.totals = self.reach.totals.into_iter().chain(reach.totals).min();
        self.batches += 1;
    }

    /// What waits, if anything does.
    fn take(&mut self) -> Option<(Batch, Reach)> {
        let Self {
            batch,
            reach,
            batches,
        } = std::mem::take(self);
        (batches > 0).then_some((batch, reach))
    }
}

/// Those of `changed` that `source` watches, or that a folder it watches is in.
fn inside(source: &dyn UsageSource, changed: &[PathBuf]) -> Vec<PathBuf> {
    let Wake::Changes(roots) = source.wake() else {
        return Vec::new();
    };
    let is_its = |path: &&PathBuf| {
        let mut roots = roots.iter();
        roots.any(|root| path.starts_with(root) || root.starts_with(path))
    };
    changed.iter().filter(is_its).cloned().collect()
}

#[derive(Default)]
struct Noted {
    requests: usize,
    reach: Reach,
}

/// Counts the requests among `facts` and remembers where they ran, and where sessions
/// began: that is known before a session's first request is.
fn note(facts: &[Fact], named: &mut Named) -> Noted {
    let mut noted = Noted::default();
    for fact in facts {
        // A total is counted where the work it covers began, which can be days before it was
        // said (`UsageTotal::counted_at`): its day is the one that changed.
        let used = match fact {
            Fact::Request(request) => Some(request.at),
            Fact::Total(total) => {
                let at = total.counted_at().min(total.at);
                noted.reach.totals = noted.reach.totals.into_iter().chain([at]).min();
                Some(at)
            }
            _ => None,
        };
        noted.reach.add(used, None, None);
        if let Fact::Limit(reading) = fact {
            noted.reach.add(None, reading.resets, Some(reading.at));
        }
        if let Fact::Request(request) = fact {
            noted.requests += 1;
            if let Some(folder) = &request.folder {
                let session = request.session.as_ref();
                let anew = session.is_some_and(|session| named.begun.contains(session));
                named.add(folder, request.at, anew);
            }
        }
        if let Fact::Session(event) = fact
            && event.event == SessionEventKind::Started
        {
            named.begun.insert(event.session.clone());
            if let Some(folder) = &event.folder {
                named.add(folder, event.at, true);
            }
        }
    }
    noted
}

#[cfg(test)]
mod tests;
