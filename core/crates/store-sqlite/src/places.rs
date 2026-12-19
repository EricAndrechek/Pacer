//! Where requests were made, as numbers: the folders with the projects they were in,
//! one after the other.

use std::collections::{BTreeMap, HashMap};

use pacer_domain::{FolderObservation, FolderState, Request, UtcMs, WriterId};
use pacer_ports::{Deriver, FolderLooks};
use rusqlite::Connection;

use crate::error::{Result, UNREADABLE};
use crate::texts::{self, REMEMBERED, Texts};
use crate::{records, subject};

/// The rows of `place` for one folder, by when each begins.
type Stays = Vec<(i64, i64)>;

#[derive(Default)]
pub struct Places {
    known: HashMap<Vec<u8>, Stays>,
    key: Vec<u8>,
    /// By how much the number of requests of a folder changed.
    changed: HashMap<i64, i64>,
}

impl Places {
    /// Where `request` was made; 0 when it does not say.
    pub fn of(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
    ) -> Result<i64> {
        let stays = self.stays(db, texts, derive, request)?;
        let begun = |(from, _): &&(i64, i64)| *from <= request.at.0;
        Ok(stays.iter().rfind(begun).map_or(0, |(_, id)| *id))
    }

    /// That one more stored request says this folder, or with -1 one less. They are
    /// counted in its first row, as that is always there.
    pub fn say(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
        more: i64,
    ) -> Result<()> {
        let first = self.stays(db, texts, derive, request)?.first();
        if let Some((_, id)) = first.copied() {
            *self.changed.entry(id).or_default() += more;
        }
        Ok(())
    }

    pub fn write(&mut self, db: &Connection) -> Result<()> {
        for (place, more) in self.changed.drain() {
            let sql = "UPDATE place SET requests = requests + ?2 WHERE id = ?1";
            db.prepare_cached(sql)?.execute([place, more])?;
        }
        Ok(())
    }

    fn stays(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        request: &Request,
    ) -> Result<&[(i64, i64)]> {
        let Some(folder) = request.folder.as_deref() else {
            return Ok(&[]);
        };
        self.key.clear();
        for text in request.writers().map(WriterId::as_str).chain([folder]) {
            self.key.extend((text.len() as u32).to_le_bytes());
            self.key.extend(text.as_bytes());
        }
        if !self.known.contains_key(&self.key) {
            let writers: Vec<&WriterId> = request.writers().collect();
            let key = [
                texts.id(db, folder)?,
                texts.id(db, &serde_json::to_string(&writers)?)?,
            ];
            let mut stays: Stays = stored(db, key)?
                .into_iter()
                .map(|(from, id, _)| (from, id))
                .collect();
            if stays.is_empty() {
                for (from, project) in projects_of(db, derive, &writers, folder)? {
                    let project = texts.id(db, &project)?;
                    stays.push((from, insert(db, key, from, project)?));
                }
            }
            if self.known.len() >= REMEMBERED {
                self.known.clear();
            }
            self.known.insert(self.key.clone(), stays);
        }
        self.known
            .get(&self.key)
            .map(Vec::as_slice)
            .ok_or(UNREADABLE)
    }

    /// Gives `folder`, or with `None` every folder, the projects it has now. Returns the
    /// places whose requests have to be counted where [`Places::of`] says now: all of a
    /// folder's when its projects begin at other times.
    pub fn find_projects(
        &mut self,
        db: &Connection,
        texts: &mut Texts,
        derive: &dyn Deriver,
        folder: Option<&str>,
    ) -> Result<Vec<i64>> {
        let only = match folder {
            Some(folder) => texts::find(db, folder)?,
            None => None,
        };
        if folder.is_some() && only.is_none() {
            return Ok(vec![]); // no request was made there
        }
        let mut moved = Vec::new();
        let sql = "SELECT DISTINCT folder, writers FROM place WHERE ?1 IS NULL OR folder = ?1";
        let keys: Vec<[i64; 2]> = db
            .prepare_cached(sql)?
            .query_map([only], |row| Ok([row.get(0)?, row.get(1)?]))?
            .collect::<rusqlite::Result<_>>()?;
        for key in keys {
            let writers: Vec<WriterId> = serde_json::from_str(&texts::read(db, key[1])?)?;
            let writers: Vec<_> = writers.iter().collect();
            let old = stored(db, key)?;
            let now = projects_of(db, derive, &writers, &texts::read(db, key[0])?)?;
            let same = old.iter().map(|it| it.0).eq(now.iter().map(|it| it.0));
            if !same {
                self.known.clear();
                for (from, id, _) in &old {
                    moved.push(*id);
                    if !now.iter().any(|(begins, _)| begins == from) {
                        // Its number may be given to another one, which is as good: the
                        // requests counted there all move to where they belong.
                        db.prepare_cached("DELETE FROM place WHERE id = ?1")?
                            .execute([*id])?;
                    }
                }
            }
            for (from, project) in now {
                let project = texts.id(db, &project)?;
                match old.iter().find(|(begun, ..)| *begun == from) {
                    Some((_, _, same)) if *same == project => {}
                    Some((_, id, _)) => {
                        let sql = "UPDATE place SET project = ?2 WHERE id = ?1";
                        db.prepare_cached(sql)?.execute([*id, project])?;
                    }
                    None => drop(insert(db, key, from, project)?),
                }
            }
        }
        Ok(moved)
    }
}

/// The stays in a folder that are stored: when each begins, its number and its project.
fn stored(db: &Connection, [folder, writers]: [i64; 2]) -> Result<Vec<(i64, i64, i64)>> {
    let sql = "SELECT since, id, project FROM place \
               WHERE folder = ?1 AND writers = ?2 ORDER BY since";
    let mut select = db.prepare_cached(sql)?;
    let stays = select.query_map([folder, writers], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(stays.collect::<rusqlite::Result<_>>()?)
}

fn insert(db: &Connection, [folder, writers]: [i64; 2], since: i64, project: i64) -> Result<i64> {
    let sql = "INSERT INTO place (folder, writers, since, project, requests) \
               VALUES (?1, ?2, ?3, ?4, 0)";
    texts::insert(db, sql, [folder, writers, since, project])
}

/// As [`Deriver::projects`] asks: for the first machine that found the folder there,
/// else for the first of all.
fn projects_of(
    db: &Connection,
    derive: &dyn Deriver,
    writers: &[&WriterId],
    folder: &str,
) -> Result<Vec<(i64, String)>> {
    let mut first = None;
    for writer in writers {
        let looks = records::about(db, "folder", &subject::folder(writer, folder))?;
        let looks: Vec<FolderObservation> = looks.into_iter().map(|one| one.fact).collect();
        if looks.iter().any(|look| look.state != FolderState::Gone) {
            first = Some((*writer, looks));
            break;
        }
        first.get_or_insert((*writer, looks));
    }
    let Some((writer, looks)) = first else {
        return Err(UNREADABLE); // every request has a writer
    };
    let looks: Vec<_> = looks.iter().collect();
    let projects = derive.projects(writer, folder, &looks);
    Ok(projects
        .into_iter()
        .map(|(UtcMs(from), project)| (from, project.to_string()))
        .collect())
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
    for one in records::of_kind::<FolderObservation>(db, "folder", i64::MIN)? {
        let look = one.fact;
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
