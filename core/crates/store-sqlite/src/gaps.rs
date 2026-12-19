//! What was written and is in no total, by the thing it was found in: see
//! [`pacer_ports::Gaps`].

use pacer_domain::{ProviderId, Slot};
use pacer_ports::{Gap, Gaps, Missed, Why};
use rusqlite::{Connection, Row, Rows, params};

use crate::error::Result;

/// Puts these in the place of what was known of their item. Says whether that was anything
/// else.
pub fn keep(db: &Connection, gaps: &Gaps) -> Result<bool> {
    let Gaps {
        provider,
        source,
        item,
        gone,
        gaps,
    } = gaps;
    let sql = "SELECT provider, slot, what, name, client, lines, gone FROM gap \
               WHERE source = ?1 AND item = ?2";
    let mut select = db.prepare_cached(sql)?;
    let known = read(select.query(params![source.as_str(), item])?)?;
    let of_it = |gap: &Gap| Missed {
        provider: provider.clone(),
        gap: gap.clone(),
        gone: *gone,
    };
    let mut new: Vec<_> = gaps.iter().map(of_it).collect();
    new.sort();
    if known == new {
        return Ok(false);
    }
    let sql = "DELETE FROM gap WHERE source = ?1 AND item = ?2";
    db.prepare_cached(sql)?
        .execute(params![source.as_str(), item])?;
    let sql = "INSERT INTO gap VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
    let mut insert = db.prepare_cached(sql)?;
    for gap in gaps {
        let (what, name) = gap.why.parts();
        insert.execute(params![
            source.as_str(),
            item,
            gap.at.0,
            what,
            name,
            gap.client.as_deref().unwrap_or_default(),
            provider.as_str(),
            gone,
            gap.lines.cast_signed(),
        ])?;
    }
    Ok(true)
}

/// Those of all items, the same ones added up.
pub fn all(db: &Connection) -> Result<Vec<Missed>> {
    let sql = "SELECT provider, slot, what, name, client, sum(lines), gone FROM gap \
               GROUP BY provider, slot, what, name, client, gone";
    read(db.prepare_cached(sql)?.query([])?)
}

fn read(mut rows: Rows) -> Result<Vec<Missed>> {
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.extend(missed(row)?);
    }
    found.sort();
    Ok(found)
}

/// `None` for a reason that only a newer Pacer knows: no answer should fail over it.
fn missed(row: &Row) -> Result<Option<Missed>> {
    let (what, name, client): (String, String, String) = (row.get(2)?, row.get(3)?, row.get(4)?);
    let Some(why) = Why::of(&what, &name) else {
        return Ok(None);
    };
    let lines: i64 = row.get(5)?;
    Ok(Some(Missed {
        provider: ProviderId::new(row.get::<_, String>(0)?),
        gap: Gap {
            at: Slot(row.get(1)?),
            why,
            client: Some(client).filter(|client| !client.is_empty()),
            lines: lines.cast_unsigned(),
        },
        gone: row.get(6)?,
    }))
}
