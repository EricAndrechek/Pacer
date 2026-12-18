//! Taking in what is new.

use std::collections::BTreeMap;
use std::time::Duration;

use pacer_domain::{Fact, ProviderId, SourceId, UtcMs};
use pacer_ports::{
    Clock, Deriver, Folders, Ledger, Pass, Provider, Rederive, SourceError, Stop, Store,
    StoreError, StoreResult, WriterRole,
};

/// How often to ask again for a ledger that another command holds.
const ASK_AGAIN: Duration = Duration::from_millis(50);

/// How many requests to count anew in one step: a fraction of a second. Others can
/// read between two steps, and a command that is killed loses one.
const COUNT_ANEW: usize = 50_000;

/// What the work is done with.
pub struct Engine<'a> {
    pub store: &'a dyn Store,
    pub rules: &'a dyn Deriver,
    pub clock: &'a dyn Clock,
    pub folders: &'a dyn Folders,
}

/// How much of it a question is worth.
pub struct Work<'a> {
    /// The agents to read, each with only the sources the question needs: whoever
    /// asks about limits does not wait for transcripts.
    pub agents: &'a [Provider],
    /// How long to wait for another command that is catching up. It does the same
    /// work, so waiting is the shorter way, up to a point.
    pub patience: Duration,
    /// How long to look at folders. What is not done by then is left for the next
    /// time, and [`Freshness::folders_left`] says how much.
    pub looking: Duration,
}

/// For whoever waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// For another command.
    Waiting,
    /// The prices or the project rules changed since the totals were made.
    CountingAnew,
    /// This many requests were read so far.
    Reading { requests: usize },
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// All that could be read was taken in.
    CaughtUp,
    /// A daemon holds the store and keeps it fresh.
    Daemon,
    /// Another command was still at it when the patience ran out.
    OtherCommand,
    /// The store took nothing, or not all of it.
    NotStored(StoreError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReport {
    pub provider: ProviderId,
    pub source: SourceId,
    pub outcome: Result<Pass, SourceError>,
}

/// The folders that requests of this pass ran in, and the newest of them in each.
pub(crate) type Named = BTreeMap<String, UtcMs>;

impl Engine<'_> {
    /// Takes in what is new, unless somebody else does. Never an error: whatever
    /// goes wrong here, the store still answers from what it has, and the answer
    /// has to say what it may be missing.
    pub fn catch_up(&self, work: &Work, progress: &mut dyn FnMut(Progress)) -> Freshness {
        let mut fresh = Freshness {
            state: State::CaughtUp,
            sources: Vec::new(),
            folders_left: 0,
        };
        let done = self
            .take_ledger(work.patience, progress)
            .and_then(|mut ledger| self.take_in(ledger.as_mut(), work, progress, &mut fresh));
        if let Err(error) = done {
            fresh.state = match error {
                StoreError::Busy(WriterRole::Daemon) => State::Daemon,
                StoreError::Busy(WriterRole::Command) => State::OtherCommand,
                error => State::NotStored(error),
            };
        }
        fresh
    }

    fn take_ledger(
        &self,
        patience: Duration,
        progress: &mut dyn FnMut(Progress),
    ) -> StoreResult<Box<dyn Ledger + '_>> {
        // Counted and not timed, so that a clock set back cannot make it longer.
        let mut left = patience.as_millis() / ASK_AGAIN.as_millis();
        loop {
            match self.store.writer(WriterRole::Command) {
                Err(StoreError::Busy(WriterRole::Command)) if left > 0 => {
                    progress(Progress::Waiting);
                    self.clock.sleep(ASK_AGAIN);
                    left -= 1;
                }
                answer => return answer,
            }
        }
    }

    fn take_in(
        &self,
        ledger: &mut dyn Ledger,
        work: &Work,
        progress: &mut dyn FnMut(Progress),
        fresh: &mut Freshness,
    ) -> StoreResult<()> {
        // First, because a store takes nothing while its totals follow other rules.
        while ledger.rederive(self.rules, COUNT_ANEW)? == Rederive::More {
            progress(Progress::CountingAnew);
        }
        let mut named = Named::new();
        let mut requests = 0;
        let mut stored = Ok(());
        for agent in work.agents {
            for source in &agent.sources {
                let from = ledger.checkpoints(&source.id(), None)?;
                let outcome = source.catch_up(None, &from, &mut |batch| {
                    requests += note(&batch.facts, &mut named);
                    progress(Progress::Reading { requests });
                    ledger.apply(batch, self.rules).map(drop).map_err(|error| {
                        stored = Err(error);
                        Stop
                    })
                });
                fresh.sources.push(SourceReport {
                    provider: agent.id.clone(),
                    source: source.id(),
                    outcome,
                });
            }
        }
        stored?;
        if let Some(agent) = work.agents.first() {
            fresh.folders_left =
                self.look_at_folders(ledger, &agent.id, &named, work.looking, progress)?;
        }
        Ok(())
    }
}

/// Counts the requests among `facts` and remembers where they ran.
fn note(facts: &[Fact], named: &mut Named) -> usize {
    let mut requests = 0;
    for fact in facts {
        if let Fact::Request(request) = fact {
            requests += 1;
            if let Some(folder) = &request.folder {
                match named.get_mut(folder) {
                    Some(newest) => *newest = request.at.max(*newest),
                    None => {
                        named.insert(folder.clone(), request.at);
                    }
                }
            }
        }
    }
    requests
}

#[cfg(test)]
mod tests;
