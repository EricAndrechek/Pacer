//! What agents wrote that is in no answer, as this Pacer does not know it.

use pacer_api::{Moment, NotUnderstood, Understood};
use pacer_domain::SlotSpan;
use pacer_engine::missing::{Unknown, What, missing};
use pacer_ports::StoreResult;

use super::Answers;

impl Answers<'_> {
    /// What was used on those days, or ever, and is not shown.
    pub(super) fn understood(&self, span: Option<SlotSpan>) -> StoreResult<Understood> {
        let missing = missing(self.store, span, self.now)?;
        let unknown = missing.unknown.into_iter().filter(Unknown::is_use);
        let told = unknown.map(|unknown| {
            let (nothing_since, numbers) = match unknown.what {
                What::Lines { nothing_since } => (nothing_since, vec![]),
                What::Tokens(names) | What::Numbers(names) => (None, names),
            };
            NotUnderstood {
                agent: unknown.agent.to_string(),
                lines: unknown.lines.lines,
                since: Moment(unknown.lines.since),
                until: Moment(unknown.lines.until),
                clients: unknown.clients,
                numbers,
                nothing_since: nothing_since.map(Moment),
                deleted: unknown.gone,
            }
        });
        Ok(told.collect::<Vec<_>>().into())
    }
}
