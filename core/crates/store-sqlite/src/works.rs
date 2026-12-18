//! What requests were made with and where, as numbers: the models with the prices
//! their costs follow, and the folders with their projects.

use std::collections::{BTreeMap, HashMap, HashSet};

use pacer_domain::{
    FolderObservation, FolderState, ModelId, ProviderId, Request, SessionId, UsageTotal, WriterId,
};
use pacer_ports::{Deriver, FolderLooks};
use rusqlite::{Connection, OptionalExtension, params};

use crate::error::Result;
use crate::texts::{self, REMEMBERED, Texts};
use crate::{records, subject};

#[derive(Default)]
pub struct Works {
    works: HashMap<[i64; 4], i64>,
    places: HashMap<Vec<u8>, i64>,
    key: Vec<u8>,
    /// Read once: there are tens of them.
    models: Option<Vec<Model>>,
    /// By how much the number of requests of a place, or of a model, changed.
    by_place: HashMap<i64, i64>,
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
    /// What `request` was made with and where.
    pub fn of_request(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
    ) -> Result<i64> {
        let place = self.place(db, texts, derive, request)?;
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

    /// Where `request` was made; 0 when it does not say.
    pub fn place(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
    ) -> Result<i64> {
        let Some(folder) = request.folder.as_deref() else {
            return Ok(0);
        };
        self.key.clear();
        for text in request.writers().map(WriterId::as_str).chain([folder]) {
            self.key.extend((text.len() as u32).to_le_bytes());
            self.key.extend(text.as_bytes());
        }
        if let Some(id) = self.places.get(&self.key) {
            return Ok(*id);
        }
        let writers: Vec<&WriterId> = request.writers().collect();
        let key = [
            texts.id(db, folder)?,
            texts.id(db, &serde_json::to_string(&writers)?)?,
        ];
        let find = "SELECT id FROM place WHERE folder = ?1 AND writers = ?2";
        let id = match db
            .prepare_cached(find)?
            .query_row(key, |row| row.get(0))
            .optional()?
        {
            Some(id) => id,
            None => {
                let project = project_of(db, derive, &writers, folder)?;
                let project = texts.id(db, &project)?;
                let sql =
                    "INSERT INTO place (folder, writers, project, requests) VALUES (?1, ?2, ?3, 0)";
                texts::insert(db, sql, [key[0], key[1], project])?
            }
        };
        if self.places.len() >= REMEMBERED {
            self.places.clear();
        }
        self.places.insert(self.key.clone(), id);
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
        let place = self.place(db, texts, derive, request)?;
        if place != 0 {
            *self.by_place.entry(place).or_default() += more;
        }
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
        for (place, more) in self.by_place.drain() {
            let sql = "UPDATE place SET requests = requests + ?2 WHERE id = ?1";
            db.prepare_cached(sql)?.execute([place, more])?;
        }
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

/// Gives the places of `folder`, or of every folder, the projects they have now.
pub fn find_projects(
    db: &Connection,
    texts: &mut Texts,
    derive: &dyn Deriver,
    folder: Option<&str>,
) -> Result<()> {
    let only = match folder {
        Some(folder) => texts::find(db, folder)?,
        None => None,
    };
    if folder.is_some() && only.is_none() {
        return Ok(()); // no request was made there
    }
    let places: Vec<(i64, i64, i64)> = db
        .prepare_cached("SELECT id, folder, writers FROM place WHERE ?1 IS NULL OR folder = ?1")?
        .query_map([only], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, folder, writers) in places {
        let writers: Vec<WriterId> = serde_json::from_str(&texts::read(db, writers)?)?;
        let writers: Vec<_> = writers.iter().collect();
        let project = project_of(db, derive, &writers, &texts::read(db, folder)?)?;
        let project = texts.id(db, &project)?;
        let mut update = db.prepare_cached("UPDATE place SET project = ?2 WHERE id = ?1")?;
        update.execute(params![id, project])?;
    }
    Ok(())
}

/// As [`Deriver::project`] asks: for the first machine that found the folder there,
/// else for the first of all.
fn project_of(
    db: &Connection,
    derive: &dyn Deriver,
    writers: &[&WriterId],
    folder: &str,
) -> Result<String> {
    let mut first = None;
    for writer in writers {
        let looks = records::about(db, "folder", &subject::folder(writer, folder))?;
        let looks: Vec<FolderObservation> = looks.into_iter().map(|(_, look)| look).collect();
        if looks.iter().any(|look| look.state != FolderState::Gone) {
            first = Some((*writer, looks));
            break;
        }
        first.get_or_insert((*writer, looks));
    }
    let Some((writer, looks)) = first else {
        return Err(crate::error::UNREADABLE); // every request has a writer
    };
    let looks: Vec<_> = looks.iter().collect();
    Ok(derive.project(writer, folder, &looks).to_string())
}

/// See [`pacer_ports::Views::folders`].
pub fn folders(db: &Connection) -> Result<Vec<FolderLooks>> {
    let mut folders: BTreeMap<(WriterId, String), Vec<FolderObservation>> = BTreeMap::new();
    let mut select = db.prepare_cached("SELECT folder, writers FROM place WHERE requests > 0")?;
    let mut rows = select.query([])?;
    while let Some(row) = rows.next()? {
        let folder = texts::read(db, row.get(0)?)?;
        let writers: Vec<WriterId> = serde_json::from_str(&texts::read(db, row.get(1)?)?)?;
        for writer in writers {
            folders.entry((writer, folder.clone())).or_default();
        }
    }
    for look in records::of_kind::<FolderObservation>(db, "folder", i64::MIN)? {
        let key = (look.writer.clone(), look.folder.clone());
        folders.entry(key).or_default().push(look);
    }
    let looks = |((writer, folder), looks)| FolderLooks {
        writer,
        folder,
        looks,
    };
    Ok(folders.into_iter().map(looks).collect())
}
