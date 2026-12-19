//! What agents wrote that is in no answer, as this Pacer does not know it.

use pacer_api::{Moment, NotUnderstood, Understood};
use pacer_domain::SlotSpan;
use pacer_engine::missing::{What, missing};
use pacer_ports::StoreResult;

use super::Answers;

impl Answers<'_> {
    /// On those days, or ever.
    pub(super) fn understood(&self, span: Option<SlotSpan>) -> StoreResult<Understood> {
        let missing = missing(self.store, span, self.now)?;
        let told = missing.unknown.into_iter().map(|unknown| {
            let (nothing_since, numbers) = match unknown.what {
                What::Lines { nothing_since } => (nothing_since, vec![]),
                What::Numbers(names) => (None, names),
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
