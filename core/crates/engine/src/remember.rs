//! What a part of Pacer writes down for itself, such as which alerts it has said. It is of
//! this computer alone, in no answer and in no export.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use pacer_domain::SourceId;
use pacer_ports::{Batch, Checkpoint, StoreError, StoreResult, WriterRole};

use crate::catch_up::Reach;
use crate::{Engine, News};

/// One text for each part, so it needs no name of its own.
const ITEM: &str = "memory";

impl Engine<'_> {
    /// What `part` wrote down last. `None` when that is nothing. It waits as
    /// [`Engine::change`] does: only who may write can look at it.
    pub fn recall(
        &self,
        part: &str,
        writer: WriterRole,
        patience: Duration,
        stopping: &AtomicBool,
    ) -> StoreResult<Option<Vec<u8>>> {
        let ledger = self.take_ledger(writer, patience, stopping, &mut |_| {})?;
        let all = ledger.checkpoints(&SourceId::new(part), None)?;
        let its = all.into_iter().find(|it| it.item == ITEM);
        Ok(its.and_then(|it| it.state))
    }

    /// Writes down `memory` in the place of what `part` wrote before, or with `None` nothing.
    /// It is in the store when this returns.
    pub fn remember(
        &self,
        part: &str,
        memory: Option<Vec<u8>>,
        writer: WriterRole,
        patience: Duration,
        stopping: &AtomicBool,
    ) -> StoreResult<News> {
        let mut ledger = self.take_ledger(writer, patience, stopping, &mut |_| {})?;
        let mut news = News {
            from: self.store.revision()?,
            ..News::default()
        };
        if !self.count_anew(ledger.as_mut(), stopping, &mut |_| {}, &mut news)? {
            return Err(StoreError::Busy(writer));
        }
        let batch = Batch {
            checkpoints: vec![Checkpoint {
                source: SourceId::new(part),
                item: ITEM.to_owned(),
                state: memory,
            }],
            // Or after a power cut it would say all of it once more.
            only_copy: true,
            ..Batch::default()
        };
        news.add(&ledger.apply(batch, self.rules)?, Reach::default());
        news.to = self.store.revision()?;
        Ok(news)
    }
}

#[cfg(test)]
mod tests {
    use pacer_ports::{Store, Views};

    use super::*;
    use crate::NEVER;
    use crate::testing::Machine;

    #[test]
    fn each_part_finds_what_it_wrote_down_and_no_answer_has_it() {
        let machine = Machine::new();
        let engine = machine.engine();
        let (writer, no_time) = (WriterRole::Command, Duration::ZERO);
        let recall = |part| engine.recall(part, writer, no_time, &NEVER).unwrap();
        let remember = |part, memory: Option<&[u8]>| {
            let memory = memory.map(<[u8]>::to_vec);
            engine.remember(part, memory, writer, no_time, &NEVER)
        };
        assert_eq!(recall("alerts"), None);
        let news = remember("alerts", Some(b"one")).unwrap();
        assert!(news.topics.is_empty() && news.from == news.to);
        remember("alerts", Some(b"two")).unwrap();
        remember("another", Some(b"three")).unwrap();
        assert_eq!(recall("alerts").as_deref(), Some(&b"two"[..]));
        remember("alerts", None).unwrap();
        assert_eq!(recall("alerts"), None);
        assert_eq!(recall("another").as_deref(), Some(&b"three"[..]));
        assert_eq!(machine.store.revision().unwrap(), news.to);

        let ledger = machine.store.writer(WriterRole::Daemon).unwrap();
        let busy = remember("alerts", Some(b"four"));
        assert_eq!(busy, Err(StoreError::Busy(WriterRole::Daemon)));
        drop(ledger);
    }
}
