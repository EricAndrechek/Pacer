//! Collections, and the folders whose projects belong to them.

use std::path::Path;

use pacer_domain::UtcMs;
use pacer_domain::settings::SettingName;
use serde_json::json;

use super::projects::{Projects, color};
use super::{Left, NO_TIME, Wish, Wishes};
use crate::error::Result;
use crate::old::{COLLECTIONS, OldStore, filled, int, texts, time};

struct Collection {
    id: String,
    name: String,
    hex: Option<String>,
    order: i64,
    at: UtcMs,
    /// Folders, as the app names projects.
    projects: Vec<String>,
    inside: Vec<String>,
    except: Vec<String>,
    folders: Vec<String>,
}

pub fn collections(old: &OldStore, projects: &Projects, wishes: &mut Wishes) -> Result<()> {
    let columns = [
        "ZID",
        "ZNAME",
        "ZCOLORHEX",
        "ZSORTORDER",
        "ZCREATEDAT",
        "ZINCLUDEPATHSJSON",
        "ZCHILDCOLLECTIONIDSJSON",
        "ZEXCLUDEPATHSJSON",
        "ZRULESJSON",
    ];
    let rows = old.rows(&COLLECTIONS, &columns, |row| {
        let (id, name) = (filled(row, 0)?, filled(row, 1)?);
        let lists = (
            texts(row, 5)?,
            texts(row, 6)?,
            texts(row, 7)?,
            texts(row, 8)?,
        );
        // Without one of its lists it would hold other projects than it did.
        let (Some(id), Some(name), (Some(projects), Some(inside), Some(except), Some(folders))) =
            (id, name, lists)
        else {
            return Ok(None);
        };
        Ok(Some(Collection {
            id,
            name,
            hex: filled(row, 2)?,
            order: int(row, 3)?.unwrap_or(0),
            at: time(row, 4)?.unwrap_or(NO_TIME),
            projects,
            inside,
            except,
            folders,
        }))
    })?;
    for collection in rows {
        let Some(it) = collection else {
            wishes.leave(Left::Unreadable);
            continue;
        };
        let here = |folders: &[String]| {
            let projects = folders.iter().flat_map(|folder| projects.of(folder));
            projects.map(|id| id.to_string()).collect::<Vec<_>>()
        };
        let value = json!({
            "name": it.name,
            "hex": it.hex.as_deref().map(color),
            "order": it.order,
            "projects": here(&it.projects),
            "inside": it.inside,
            "except": here(&it.except),
        });
        wishes.add(Wish::new(
            SettingName::Collection(it.id.clone()),
            value,
            it.at,
        ));
        let folders: Vec<_> = it
            .folders
            .iter()
            .filter_map(|it| whole(it, &old.home))
            .collect();
        if !folders.is_empty() {
            let name = SettingName::CollectionFolders(it.id);
            wishes.add(Wish::new(name, json!({"folders": folders}), it.at));
        }
    }
    Ok(())
}

/// The same folder or pattern as a whole path. `None` for one that no folder is like: the
/// app compared them with whole paths too.
fn whole(folder: &str, home: &Path) -> Option<String> {
    let in_home = match folder.strip_prefix('~') {
        Some("") => Some(""),
        Some(rest) => rest.starts_with('/').then_some(rest),
        None => None,
    };
    if let Some(rest) = in_home {
        return Some(format!("{}{rest}", home.to_str()?));
    }
    if folder.starts_with('/') {
        return Some(folder.to_owned());
    }
    // Any number of folders, so also all of them from the root on.
    folder.starts_with("**").then(|| format!("/{folder}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_a_whole_path() {
        for (folder, expected) in [
            ("/work/acme", Some("/work/acme")),
            ("/work/*/app", Some("/work/*/app")),
            ("~/work/acme", Some("/home/alex/work/acme")),
            ("~", Some("/home/alex")),
            ("**/acme-*", Some("/**/acme-*")),
            ("acme", None),
            ("~sam/work", None),
            ("", None),
        ] {
            let found = whole(folder, Path::new("/home/alex"));
            assert_eq!(found.as_deref(), expected, "{folder}");
        }
    }
}
