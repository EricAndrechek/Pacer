//! Usage known only as a total, and whether it is counted: only while no request is
//! known that it covers. Few providers report any, so nearly always there are none.
//! Those that are never counted (`UsageTotal::counted`) are only kept, as records with
//! no subject, and nothing here sees them.

use std::collections::{BTreeMap, HashMap};

use pacer_domain::{AccountId, Request, UsageTotal, UtcMs};
use rusqlite::{Connection, OptionalExtension};

use crate::error::Result;
use crate::{records, subject};

#[derive(Default)]
pub struct Totals {
    /// `None`: not looked yet.
    any: Option<bool>,
    /// By subject: a session, or all of a provider's work.
    known: HashMap<String, Vec<(i64, UsageTotal)>>,
    /// Those to look at again before the batch is done.
    unsure: BTreeMap<i64, UsageTotal>,
}

impl Totals {
    pub fn any(&mut self, db: &Connection) -> Result<bool> {
        if let Some(any) = self.any {
            return Ok(any);
        }
        let sql = "SELECT 1 FROM record WHERE kind = 'total' AND about <> 0 LIMIT 1";
        let found: Option<i64> = db.query_row(sql, [], |row| row.get(0)).optional()?;
        Ok(*self.any.insert(found.is_some()))
    }

    /// To be called when a total was stored as change `n`.
    pub fn stored(&mut self, n: i64, total: UsageTotal) {
        if !total.counted {
            return;
        }
        self.any = Some(true);
        self.known.clear();
        self.unsure.insert(n, total);
    }

    /// To be called when the total that was change `n` is no longer.
    pub fn gone(&mut self, n: i64) {
        self.known.clear();
        self.unsure.remove(&n);
    }

    /// A request of this account was added to the sums or taken away.
    pub fn changed(
        &mut self,
        db: &Connection,
        request: &Request,
        account: Option<&AccountId>,
    ) -> Result<()> {
        if !self.any(db)? {
            return Ok(());
        }
        let of_session = request.session.as_ref();
        let of_session = of_session.map(|session| subject::session(&request.provider, session));
        let subjects = of_session
            .into_iter()
            .chain([subject::work_of(&request.provider)]);
        for about in subjects {
            if !self.known.contains_key(&about) {
                if self.known.len() >= 1_000 {
                    self.known.clear();
                }
                let totals = records::about(db, "total", &about)?;
                let totals = totals.into_iter().map(|one| (one.n, one.fact));
                self.known.insert(about.clone(), totals.collect());
            }
            for (n, total) in self.known.get(&about).into_iter().flatten() {
                if !self.unsure.contains_key(n) && total.covers(request, account) {
                    self.unsure.insert(*n, total.clone());
                }
            }
        }
        Ok(())
    }

    pub fn doubt_all(&mut self, db: &Connection) -> Result<()> {
        for (n, record) in records::after(db, 0, i64::MAX)? {
            if let pacer_domain::Record::Fact(pacer_domain::Fact::Total(total)) = record
                && total.counted
            {
                self.unsure.insert(n, total);
            }
        }
        Ok(())
    }

    pub fn take_unsure(&mut self) -> BTreeMap<i64, UsageTotal> {
        std::mem::take(&mut self.unsure)
    }

    /// The row of `usage` a total is counted in, if it is.
    pub fn standing(&self, db: &Connection, n: i64) -> Result<Option<i64>> {
        let mut find = db.prepare_cached("SELECT used FROM standing WHERE n = ?1")?;
        Ok(find.query_row([n], |row| row.get(0)).optional()?)
    }

    pub fn stand(&self, db: &Connection, n: i64, used: i64, at: UtcMs) -> Result<()> {
        let mut insert = db.prepare_cached("INSERT INTO standing VALUES (?1, ?2, ?3)")?;
        insert.execute([n, used, at.0])?;
        Ok(())
    }

    pub fn lay_down(&self, db: &Connection, n: i64) -> Result<()> {
        db.prepare_cached("DELETE FROM standing WHERE n = ?1")?
            .execute([n])?;
        Ok(())
    }
}
