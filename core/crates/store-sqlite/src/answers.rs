//! How much was used, and the sessions it was used in: from the sums.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use pacer_domain::{ProviderId, SessionEvent, SessionEventKind, SessionId, Slot, Usage, UtcMs};
use pacer_ports::{
    Bucket, Dim, Filter, Grain, SessionQuery, SessionSummary, StoreError, UsageQuery, UsageRow,
};
use rusqlite::{Connection, Row};

use crate::error::Result;
use crate::requests::Reader;
use crate::sums::{self, usage_columns};
use crate::{records, subject, texts};

/// Whose and what a row of `usage` is, as numbers of texts; 0 when it is not known.
/// Every text has one number, so equal numbers are equal names.
#[derive(Debug, Clone, Copy)]
struct Of {
    provider: i64,
    account: i64,
    project: i64,
    model: i64,
    session: i64,
    folder: i64,
}

impl Of {
    fn dim(&self, dim: Dim) -> i64 {
        match dim {
            Dim::Provider => self.provider,
            Dim::Account => self.account,
            Dim::Project => self.project,
            Dim::Model => self.model,
            Dim::Session => self.session,
            Dim::Folder => self.folder,
        }
    }
}

/// A [`Filter`] and a span, in the store's numbers.
struct Wanted {
    providers: Option<BTreeSet<i64>>,
    accounts: Option<BTreeSet<i64>>,
    projects: Option<BTreeSet<i64>>,
    models: Option<BTreeSet<i64>>,
    sessions: Option<BTreeSet<i64>>,
    folders: Option<BTreeSet<i64>>,
    from: i64,
    to: i64,
}

impl Wanted {
    fn new(db: &Connection, filter: &Filter, span: Option<pacer_domain::SlotSpan>) -> Result<Self> {
        fn ids<'t>(
            db: &Connection,
            texts: Option<impl Iterator<Item = &'t str>>,
        ) -> Result<Option<BTreeSet<i64>>> {
            let find = |texts: &mut dyn Iterator<Item = &'t str>| {
                texts
                    .filter_map(|text| texts::find(db, text).transpose())
                    .collect()
            };
            texts.map(|mut texts| find(&mut texts)).transpose()
        }
        let Filter {
            providers,
            accounts,
            projects,
            models,
            sessions,
            folders,
        } = filter;
        Ok(Self {
            providers: ids(
                db,
                providers
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            accounts: ids(
                db,
                accounts
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            projects: ids(
                db,
                projects
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            models: ids(
                db,
                models.as_ref().map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            sessions: ids(
                db,
                sessions
                    .as_ref()
                    .map(|ids| ids.iter().map(|id| id.as_str())),
            )?,
            folders: ids(
                db,
                folders
                    .as_ref()
                    .map(|folders| folders.iter().map(|it| &**it)),
            )?,
            from: span.map_or(i64::MIN, |span| span.from.0),
            to: span.map_or(i64::MAX, |span| span.to.0),
        })
    }

    fn fits(&self, of: &Of) -> bool {
        let fits = |wanted: &Option<BTreeSet<i64>>, id| {
            wanted.as_ref().is_none_or(|ids| ids.contains(&id))
        };
        fits(&self.providers, of.provider)
            && fits(&self.accounts, of.account)
            && fits(&self.projects, of.project)
            && fits(&self.models, of.model)
            && fits(&self.sessions, of.session)
            && fits(&self.folders, of.folder)
    }

    /// Whether [`Wanted::each`] goes through the rows a slot after the other, none twice: where
    /// it reads all of the table in one go, which SQLite is asked to do in that order.
    fn in_turn(&self) -> bool {
        self.sessions.is_none()
    }

    /// Goes through the rows of `usage` that match. `columns` come after the first three.
    fn each(
        &self,
        db: &Connection,
        columns: &str,
        mut each: impl FnMut(Slot, Of, &Row) -> Result<()>,
    ) -> Result<()> {
        let mut works = Works::default();
        let mut visit = |row: &Row| {
            let mut of = works.of(db, row.get(1)?)?;
            of.account = row.get(2)?;
            if self.fits(&of) {
                each(Slot(row.get(0)?), of, row)
            } else {
                Ok(())
            }
        };
        let span = "slot >= ?1 AND slot < ?2";
        let Some(sessions) = &self.sessions else {
            // The order the table is in, so nothing is sorted: said for `in_turn`.
            let sql = format!(
                "SELECT slot, work, account, {columns} FROM usage WHERE {span} ORDER BY slot"
            );
            let mut select = db.prepare_cached(&sql)?;
            let mut rows = select.query([self.from, self.to])?;
            while let Some(row) = rows.next()? {
                visit(row)?;
            }
            return Ok(());
        };
        let sql = format!(
            "SELECT slot, work, account, {columns} FROM work CROSS JOIN usage ON usage.work = work.id \
             WHERE {span} AND work.session = ?3"
        );
        let mut select = db.prepare_cached(&sql)?;
        for session in sessions {
            let mut rows = select.query([self.from, self.to, *session])?;
            while let Some(row) = rows.next()? {
                visit(row)?;
            }
        }
        Ok(())
    }
}

/// What was looked up of `work`.
#[derive(Default)]
struct Works(HashMap<i64, Of>);

impl Works {
    fn of(&mut self, db: &Connection, work: i64) -> Result<Of> {
        if let Some(of) = self.0.get(&work) {
            return Ok(*of);
        }
        let sql = "SELECT work.provider, session, coalesce(model.name, 0), \
                          coalesce(project, 0), coalesce(folder, 0) \
                   FROM work LEFT JOIN model ON model.id = work.model \
                   LEFT JOIN place ON place.id = work.place WHERE work.id = ?1";
        let of = db.prepare_cached(sql)?.query_row([work], |row| {
            Ok(Of {
                provider: row.get(0)?,
                account: 0,
                project: row.get(3)?,
                model: row.get(2)?,
                session: row.get(1)?,
                folder: row.get(4)?,
            })
        })?;
        self.0.insert(work, of);
        Ok(of)
    }
}

/// Texts by their numbers, each read once.
#[derive(Default)]
struct Names(HashMap<i64, String>);

impl Names {
    fn name(&mut self, db: &Connection, id: i64) -> Result<String> {
        if let Some(name) = self.0.get(&id) {
            return Ok(name.clone());
        }
        let name = texts::read(db, id)?;
        self.0.insert(id, name.clone());
        Ok(name)
    }
}

/// Refuses to answer between a [`crate::file::Step`] that makes all totals wrong and the
/// count that follows it. There can be none then, which is not to say that nothing was used.
pub(crate) fn are_counted(db: &Connection) -> Result<()> {
    let mut select = db.prepare_cached("SELECT counting FROM meta")?;
    match select.query_row([], |row| row.get::<_, i64>(0))? {
        0 => Err(StoreError::Failed {
            what: "reading totals that have to be counted again first",
            code: None,
        }
        .into()),
        _ => Ok(()),
    }
}

/// One row of an answer, as it is added up.
struct Group {
    usage: Usage,
    first: i64,
    last: i64,
    /// With the agent whose it is. Most rows of `usage` are of the same as the one before.
    sessions: HashSet<(i64, i64)>,
}

/// See [`pacer_ports::Views::usage`].
pub fn usage(db: &Connection, query: &UsageQuery) -> Result<Vec<UsageRow>> {
    are_counted(db)?;
    let wanted = Wanted::new(db, &query.filter, query.span)?;
    let mut names = Names::default();
    let folded = folded(db, query, &mut names)?;
    let mut groups: BTreeMap<Bucket, HashMap<Vec<i64>, Group>> = BTreeMap::new();
    let mut before: Option<(Slot, Bucket)> = None;
    let mut key = Vec::new();
    let mut answer = Vec::new();
    // By quarter of an hour, a slot's rows are told as soon as the next slot begins, where they
    // come a slot after the other, and its sums are added up where the last one's were. Kept
    // until the end, all that was ever used by quarter of an hour was 12,000 tables of a
    // kilobyte each on one Mac, with their keys and sessions 15 MB, for the forecasts'
    // reading of what was spent.
    let in_turn = query.grain == Grain::Slot && wanted.in_turn();
    let mut spare = None;
    let columns = concat!("first, last, ", usage_columns!());
    wanted.each(db, columns, |slot, mut of, row| {
        let bucket = match before {
            Some((same, bucket)) if same == slot => bucket,
            // Every moment of a slot is in the same hour and day: see pacer_domain's time.rs.
            _ => match query.grain {
                Grain::Slot => Bucket::Slot(slot),
                Grain::Hour => Bucket::Hour(query.zone.hour_of(slot.start())),
                Grain::Day => Bucket::Day(query.zone.day_of(slot.start())),
                Grain::Month => Bucket::Month(query.zone.day_of(slot.start()).month()),
                Grain::Whole => Bucket::Whole,
            },
        };
        if in_turn && before.is_some_and(|(_, last)| last != bucket) {
            tell(db, &mut names, &mut groups, &mut answer, &mut spare)?;
        }
        before = Some((slot, bucket));
        of.project = folded.get(&of.project).copied().unwrap_or(of.project);
        key.clear();
        key.extend(query.by.iter().map(|dim| of.dim(*dim)));
        let (first, last): (i64, i64) = (row.get(3)?, row.get(4)?);
        let usage = sums::usage(row, 5)?;
        let groups = groups
            .entry(bucket)
            .or_insert_with(|| spare.take().unwrap_or_default());
        let group = match groups.get_mut(&key) {
            Some(group) => {
                group.usage.add(&usage);
                group.first = group.first.min(first);
                group.last = group.last.max(last);
                group
            }
            None => groups.entry(key.clone()).or_insert(Group {
                usage,
                first,
                last,
                sessions: HashSet::new(),
            }),
        };
        if of.session != 0 {
            group.sessions.insert((of.provider, of.session));
        }
        Ok(())
    })?;
    tell(db, &mut names, &mut groups, &mut answer, &mut spare)?;
    Ok(answer)
}

/// Adds the rows of `groups` to `answer`, in the order of the buckets and of what each row is
/// of, and leaves none. The last table is `spare` then, empty, for the next bucket.
fn tell(
    db: &Connection,
    names: &mut Names,
    groups: &mut BTreeMap<Bucket, HashMap<Vec<i64>, Group>>,
    answer: &mut Vec<UsageRow>,
    spare: &mut Option<HashMap<Vec<i64>, Group>>,
) -> Result<()> {
    while let Some((bucket, mut groups)) = groups.pop_first() {
        let from = answer.len();
        answer.reserve(groups.len());
        for (key, group) in groups.drain() {
            let name = |id| (id != 0).then(|| names.name(db, id)).transpose();
            answer.push(UsageRow {
                bucket,
                by: key.into_iter().map(name).collect::<Result<_>>()?,
                usage: group.usage,
                first: UtcMs(group.first),
                last: UtcMs(group.last),
                sessions: group.sessions.len() as u64,
            });
        }
        answer[from..].sort_by(|one, other| one.by.cmp(&other.by));
        *spare = Some(groups);
    }
    Ok(())
}

/// [`UsageQuery::folded`] in the store's numbers. A project that another one is told under
/// and that nothing was ever used in has none, and gets one below those.
fn folded(db: &Connection, query: &UsageQuery, names: &mut Names) -> Result<HashMap<i64, i64>> {
    let mut folded = HashMap::new();
    if !query.by.contains(&Dim::Project) {
        return Ok(folded);
    }
    let mut made_up = BTreeMap::new();
    for (project, other) in &query.folded {
        let Some(project) = texts::find(db, project.as_str())? else {
            continue;
        };
        let other = match texts::find(db, other.as_str())? {
            Some(other) => other,
            None => {
                let next = -1 - made_up.len() as i64;
                let id = *made_up.entry(other).or_insert(next);
                names.0.insert(id, other.to_string());
                id
            }
        };
        folded.insert(project, other);
    }
    Ok(folded)
}

/// What a session did, as far as it matches: from when to when, and the rows of `usage` with
/// when the last of each was.
struct Spell {
    first: i64,
    last: i64,
    used: Vec<(i64, i64)>,
}

/// See [`pacer_ports::Views::sessions`].
pub fn sessions(db: &Connection, query: &SessionQuery) -> Result<Vec<SessionSummary>> {
    are_counted(db)?;
    let wanted = Wanted::new(db, &query.filter, query.span)?;
    let mut spells: HashMap<(i64, i64), Spell> = HashMap::new();
    wanted.each(db, "first, last, usage.id", |_, of, row| {
        if of.session != 0 {
            let (first, last): (i64, i64) = (row.get(3)?, row.get(4)?);
            let of = (of.provider, of.session);
            let spell = spells.entry(of).or_insert(Spell {
                first,
                last,
                used: Vec::new(),
            });
            spell.first = spell.first.min(first);
            spell.last = spell.last.max(last);
            spell.used.push((last, row.get(5)?));
        }
        Ok(())
    })?;
    let after = query.after.as_ref();
    let mut sessions: Vec<_> = spells.into_iter().collect();
    sessions.retain(|(_, spell)| after.is_none_or(|(Reverse(after), ..)| spell.last <= after.0));
    // Names are read only of those that can be on the page: for most, when the session
    // was last used says that it is not.
    sessions.sort_by_key(|(_, spell)| Reverse(spell.last));
    let mut page: Vec<(SessionSummary, Spell)> = Vec::new();
    for ((provider, session), spell) in sessions {
        let is_full = page.len() >= query.limit;
        if is_full && page.last().is_none_or(|(end, _)| end.last.0 != spell.last) {
            break;
        }
        let summary = SessionSummary {
            provider: ProviderId::new(texts::read(db, provider)?),
            session: SessionId::new(texts::read(db, session)?),
            name: None,
            client: None,
            first: UtcMs(spell.first),
            last: UtcMs(spell.last),
        };
        if after.is_none_or(|after| summary.place() > *after) {
            page.push((summary, spell));
        }
    }
    page.sort_by_cached_key(|(summary, _)| summary.place());
    page.truncate(query.limit);
    let mut reader = Reader::default();
    let page = page.into_iter().map(|(mut summary, spell)| {
        summary.client = client(db, &mut reader, spell.used)?;
        let about = subject::session(&summary.provider, &summary.session);
        let events = records::about::<SessionEvent>(db, "session", &about)?;
        let mut names = events.into_iter().map(|one| one.fact);
        let last = names.rfind(|event| event.event == SessionEventKind::Named);
        summary.name = last.and_then(|event| event.name);
        Ok(summary)
    });
    page.collect()
}

/// What the last request in these rows of `usage`, each with when its last was, says of the
/// agent's version.
fn client(
    db: &Connection,
    reader: &mut Reader,
    mut used: Vec<(i64, i64)>,
) -> Result<Option<String>> {
    used.sort_by_key(|(last, _)| Reverse(*last));
    let mut found: Option<(UtcMs, Option<String>)> = None;
    for (last, used) in used {
        // Where the last of a row was a total, a request of another one can be later than
        // those of this one.
        if found.as_ref().is_some_and(|(at, _)| at.0 > last) {
            break;
        }
        let of_row = reader.last_in(db, used)?.into_iter();
        found = of_row.map(|it| (it.at, it.client)).chain(found).max();
    }
    Ok(found.and_then(|(_, client)| client))
}
