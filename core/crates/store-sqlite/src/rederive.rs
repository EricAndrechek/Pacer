//! New prices and project rules, in steps.
//!
//! The sums keep answering by the old rules while new costs are worked out beside them
//! in `reprice`, one row of `usage` after another. A batch that changes a row drops its
//! new cost (sums.rs), which is then worked out again, so nothing a batch brings has to
//! be known here. The last step puts the new costs in place, a row of `usage` each and
//! not a request. Projects are that last step: there are as many as folders.
//!
//! **Two versions of Pacer on one store**, such as a daemon that still runs and a command
//! that was just updated, have different rules. Each would find totals that are not its
//! own and count everything again, in turns, for ever. So a store remembers the Pacer
//! that began to count it last, and an older one with other rules leaves it alone. Versions
//! decide and not the rules themselves, because of two price lists neither is a higher
//! number. With the same rules nothing is counted again, and any version may write.

use pacer_domain::{Cost, UsageTotal};
use pacer_ports::{Rederive, StoreError};
use rusqlite::{Connection, params};

use crate::counting::{COUNTING, PACER, Writing};
use crate::error::Result;
use crate::sums;

impl Writing<'_> {
    /// Comes before a change of the rules, unless a newer Pacer has made the ones there are.
    pub fn take_over(&self) -> Result<()> {
        let sql = "SELECT counted_by FROM meta";
        let counted_by: i64 = self.db.query_row(sql, [], |row| row.get(0))?;
        if counted_by > PACER {
            return Err(StoreError::CountedByNewer.into());
        }
        // Not only when all is done. Several commands may do it a part at a time, and an
        // older Pacer that came in between would begin to undo it.
        if counted_by < PACER {
            self.db
                .execute("UPDATE meta SET counted_by = ?1", [PACER])?;
        }
        Ok(())
    }

    pub fn rederive(&mut self, requests: usize) -> Result<Rederive> {
        let sql = "SELECT counting, projects FROM meta";
        let (counting, projects): (i64, Option<i64>) = self
            .db
            .query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
        if counting != COUNTING {
            // Not in steps: it happens once, when a new Pacer counts another way, and
            // until it is done there are no sums to answer with.
            self.count_everything()?;
            self.finish()?;
            return Ok(Rederive::Done);
        }
        let models = self.aim()?;
        let mut left = i64::try_from(requests).unwrap_or(i64::MAX).max(1);
        for model in &models {
            left = self.reprice(*model, left)?;
            if left == 0 {
                return Ok(Rederive::More);
            }
        }
        let version = self.derive.project_version().cast_signed();
        let moved = projects.is_some_and(|known| known != version);
        if models.is_empty() && !moved {
            return Ok(Rederive::Done);
        }
        self.db.execute_batch(
            "UPDATE usage SET costs = new.costs, unpriced = new.unpriced \
               FROM reprice AS new WHERE new.used = usage.id; \
             DELETE FROM reprice; \
             UPDATE model SET version = target, target = NULL WHERE target IS NOT NULL;",
        )?;
        self.memory.sums = Default::default();
        self.memory.works = Default::default();
        if moved {
            self.find_projects(None)?;
            self.settle_totals()?;
            self.memory.sums.write(self.db)?;
        }
        self.finish()?;
        Ok(Rederive::Done)
    }

    /// The answers changed, so the revision must.
    fn finish(&mut self) -> Result<()> {
        let n = self.next();
        let projects = self.derive.project_version().cast_signed();
        let sql = "UPDATE meta SET changes = ?1, counting = ?2, projects = ?3";
        self.db.execute(sql, [n, COUNTING, projects])?;
        Ok(())
    }

    /// The models whose prices changed. What was worked out for other prices goes.
    fn aim(&mut self) -> Result<Vec<i64>> {
        let mut changed = Vec::new();
        for model in self.memory.works.models(self.db)? {
            let version = self
                .derive
                .cost_version(&model.provider, &model.name)
                .cast_signed();
            let target = (model.requests > 0 && version != model.version).then_some(version);
            if model.target != target {
                self.db.execute(
                    "DELETE FROM reprice WHERE used IN \
                     (SELECT usage.id FROM work JOIN usage ON usage.work = work.id WHERE model = ?1)",
                    [model.id],
                )?;
                let sql = "UPDATE model SET target = ?2 WHERE id = ?1";
                self.db.execute(sql, params![model.id, target])?;
                model.target = target;
            }
            changed.extend(target.map(|_| model.id));
        }
        Ok(changed)
    }

    /// Works out new costs for about `most` requests of a model, and says how many it
    /// could have done more: 0 when there may be some left.
    fn reprice(&mut self, model: i64, most: i64) -> Result<i64> {
        let sql = "SELECT usage.id, reprice.upto, reprice.costs, reprice.unpriced \
                   FROM work JOIN usage ON usage.work = work.id \
                   LEFT JOIN reprice ON reprice.used = usage.id \
                   WHERE work.model = ?1 AND (reprice.used IS NULL OR reprice.upto IS NOT NULL) LIMIT ?2";
        let mut left = most;
        let mut select = self.db.prepare_cached(sql)?;
        let mut found = select.query([model, most])?;
        let mut rows = Vec::new();
        while let Some(row) = found.next()? {
            // What was worked out of it so far.
            let begun = match row.get(3)? {
                Some(unpriced) => Some((sums::costs(row, 2)?, unpriced)),
                None => None,
            };
            rows.push((row.get(0)?, row.get::<_, Option<i64>>(1)?, begun));
        }
        for (used, upto, begun) in rows {
            if left == 0 {
                break;
            }
            // A total has no price whatever the rules say.
            let (mut cost, mut unpriced) = match begun {
                Some(begun) => begun,
                None => (Cost::default(), requests_of_totals(self.db, used)?),
            };
            let counted = self
                .memory
                .reader
                .counted_in(self.db, used, upto.unwrap_or(0), left)?;
            for stored in &counted {
                match self.derive.cost(&stored.request) {
                    Some(its) => cost.add(&its),
                    None => unpriced += 1,
                }
            }
            let is_all = (counted.len() as i64) < left;
            let upto = counted.last().filter(|_| !is_all).map(|last| last.n);
            let sql = "INSERT OR REPLACE INTO reprice VALUES (?1, ?2, ?3, ?4)";
            self.db.prepare_cached(sql)?.execute(params![
                used,
                upto,
                sums::pack_costs(&cost),
                unpriced
            ])?;
            left = (left - (counted.len() as i64).max(1)).max(0);
        }
        Ok(left)
    }
}

/// How many requests the totals that are counted in a row of `usage` stand for.
fn requests_of_totals(db: &Connection, used: i64) -> Result<i64> {
    let sql = "SELECT body FROM standing JOIN record ON record.n = standing.n WHERE used = ?1";
    let mut select = db.prepare_cached(sql)?;
    let mut rows = select.query([used])?;
    let mut requests = 0;
    while let Some(row) = rows.next()? {
        let body = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
        let total: UsageTotal = serde_json::from_str(body)?;
        requests += total.requests.unwrap_or(0).cast_signed();
    }
    Ok(requests)
}
