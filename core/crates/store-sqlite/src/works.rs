//! What requests were made with and where, as numbers, and the models with the prices
//! their costs follow.

use std::collections::{HashMap, HashSet};

use pacer_domain::{ModelId, ProviderId, Request, SessionId, UsageTotal};
use pacer_ports::Deriver;
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::Result;
use crate::texts::{self, REMEMBERED, Texts};

#[derive(Default)]
pub struct Works {
    works: HashMap<[i64; 4], i64>,
    /// Read once: there are tens of them.
    models: Option<Vec<Model>>,
    /// The models whose number of requests changed.
    by_model: HashSet<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: i64,
    pub provider: ProviderId,
    pub name: ModelId,
    /// How many stored requests say this. With none, only totals do, and no price
    /// matters to those.
    pub requests: i64,
    /// [`Deriver::cost_version`] that its costs follow.
    pub version: i64,
    /// The one that new costs are being worked out for.
    pub target: Option<i64>,
}

impl Works {
    /// What `request` was made with, and where.
    pub fn of_request(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
        place: i64,
    ) -> Result<i64> {
        let Request {
            provider,
            session,
            model,
            ..
        } = request;
        self.work(
            db,
            texts,
            derive,
            (provider, session.as_ref(), model.as_ref(), place),
        )
    }

    pub fn of_total(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        total: &UsageTotal,
    ) -> Result<i64> {
        let UsageTotal {
            provider,
            session,
            model,
            ..
        } = total;
        self.work(
            db,
            texts,
            derive,
            (provider, session.as_ref(), model.as_ref(), 0),
        )
    }

    fn work(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        (provider, session, model, place): (&ProviderId, Option<&SessionId>, Option<&ModelId>, i64),
    ) -> Result<i64> {
        let model = match model {
            Some(model) => self.model(db, texts, derive, provider, model)?,
            None => 0,
        };
        let provider = texts.id(db, provider.as_str())?;
        let session = texts.id_or_none(db, session.map(SessionId::as_str))?;
        let key = [session, model, place, provider];
        if let Some(id) = self.works.get(&key) {
            return Ok(*id);
        }
        let find = "SELECT id FROM work WHERE session = ?1 AND model = ?2 AND place = ?3 AND provider = ?4";
        let add = "INSERT INTO work (session, model, place, provider) VALUES (?1, ?2, ?3, ?4)";
        let id = match db
            .prepare_cached(find)?
            .query_row(key, |row| row.get(0))
            .optional()?
        {
            Some(id) => id,
            None => texts::insert(db, add, key)?,
        };
        if self.works.len() >= REMEMBERED {
            self.works.clear();
        }
        self.works.insert(key, id);
        Ok(id)
    }

    pub fn models(&mut self, db: &Connection) -> Result<&mut Vec<Model>> {
        let models = match self.models.take() {
            Some(models) => models,
            None => {
                let mut select =
                    db.prepare("SELECT id, provider, name, requests, version, target FROM model")?;
                let mut rows = select.query([])?;
                let mut models = Vec::new();
                while let Some(row) = rows.next()? {
                    models.push(Model {
                        id: row.get(0)?,
                        provider: ProviderId::new(texts::read(db, row.get(1)?)?),
                        name: ModelId::new(texts::read(db, row.get(2)?)?),
                        requests: row.get(3)?,
                        version: row.get(4)?,
                        target: row.get(5)?,
                    });
                }
                models
            }
        };
        Ok(self.models.insert(models))
    }

    fn model(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        provider: &ProviderId,
        name: &ModelId,
    ) -> Result<i64> {
        let models = self.models(db)?;
        if let Some(model) = models
            .iter()
            .find(|m| m.name == *name && m.provider == *provider)
        {
            return Ok(model.id);
        }
        let version = derive.cost_version(provider, name).cast_signed();
        let sql = "INSERT INTO model (provider, name, version, requests) VALUES (?1, ?2, ?3, 0)";
        let row = [
            texts.id(db, provider.as_str())?,
            texts.id(db, name.as_str())?,
            version,
        ];
        let id = texts::insert(db, sql, row)?;
        models.push(Model {
            id,
            provider: provider.clone(),
            name: name.clone(),
            requests: 0,
            version,
            target: None,
        });
        Ok(id)
    }

    /// That one more stored request says this, or with -1 one less.
    pub fn say(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
        more: i64,
    ) -> Result<()> {
        let Request {
            provider,
            model: Some(name),
            ..
        } = request
        else {
            return Ok(());
        };
        let id = self.model(db, texts, derive, provider, name)?;
        self.by_model.insert(id);
        for model in self.models(db)?.iter_mut().filter(|model| model.id == id) {
            if model.requests == 0 {
                // New here, so its costs follow the rules at hand.
                model.version = derive.cost_version(provider, name).cast_signed();
                model.target = None;
            }
            model.requests += more;
        }
        Ok(())
    }

    pub fn write(&mut self, db: &Connection) -> Result<()> {
        let changed = std::mem::take(&mut self.by_model);
        for model in self
            .models(db)?
            .iter()
            .filter(|model| changed.contains(&model.id))
        {
            let Model {
                id,
                requests,
                version,
                target,
                ..
            } = model;
            let sql = "UPDATE model SET requests = ?2, version = ?3, target = ?4 WHERE id = ?1";
            db.prepare_cached(sql)?
                .execute(params![id, requests, version, target])?;
        }
        Ok(())
    }
}
