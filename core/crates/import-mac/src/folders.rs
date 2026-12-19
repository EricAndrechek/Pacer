//! What git said about folders, from `ProjectPathProbe`.

use pacer_domain::{
    Extras, Fact, FolderObservation, FolderState, Remote, RemoteAddress, Repository, UtcMs,
    WriterId,
};
use pacer_source_claude::provider;

use crate::error::Result;
use crate::mark;
use crate::old::{FOLDERS, OldStore, filled, time};

/// Where a Mac clears up by itself.
const TEMPORARY: [&str; 6] = [
    "/tmp/",
    "/private/tmp/",
    "/var/tmp/",
    "/private/var/tmp/",
    "/var/folders/",
    "/private/var/folders/",
];

pub struct Folders {
    pub looks: Vec<FolderObservation>,
    /// Rows that do not say enough.
    pub left: u64,
}

pub fn folders(old: &OldStore, writer: &WriterId) -> Result<Folders> {
    let (mut looks, mut left) = (vec![], 0);
    if !old.has(&FOLDERS) {
        return Ok(Folders { looks, left });
    }
    let columns = old.columns(&FOLDERS, &["ZPROBEDAT", "ZPATH", "ZGITROOT", "ZORIGINURL"]);
    let sql = format!("SELECT {columns} FROM {} ORDER BY Z_PK", FOLDERS.name);
    old.each(&sql, [], |row| {
        let at = time(row, 0)?;
        let (folder, top, address) = (filled(row, 1)?, filled(row, 2)?, filled(row, 3)?);
        let look = match (at, folder, top, address) {
            (Some(at), Some(folder), Some(top), Some(address)) => {
                look(writer, at, folder, top, &address)
            }
            _ => None,
        };
        match look {
            Some(look) => looks.push(look),
            None => left += 1,
        }
        Ok(true)
    })?;
    Ok(Folders { looks, left })
}

fn look(
    writer: &WriterId,
    at: UtcMs,
    folder: String,
    top: String,
    address: &str,
) -> Option<FolderObservation> {
    let subpath = below(&folder, &top)?.to_owned();
    let address = RemoteAddress::parse(address);
    if address.as_str().is_empty() || is_temporary(&folder) {
        return None;
    }
    let origin = Remote {
        name: "origin".to_owned(),
        address,
        extras: Extras::default(),
    };
    let mut look = FolderObservation {
        provider: provider(),
        writer: writer.clone(),
        at,
        folder,
        state: FolderState::Repository,
        temporary: false,
        repository: Some(Repository {
            // The app did not look whether it was a worktree of another.
            main: top.clone(),
            top,
            subpath,
            remotes: vec![origin],
            ..Repository::default()
        }),
        extras: Extras::default(),
    };
    mark(&mut look.extras);
    Fact::from(look.clone()).check().is_ok().then_some(look)
}

/// What is left of `folder` inside `top`, nothing when they are one.
fn below<'a>(folder: &'a str, top: &str) -> Option<&'a str> {
    let rest = folder.strip_prefix(top.trim_end_matches('/'))?;
    (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_matches('/'))
}

fn is_temporary(folder: &str) -> bool {
    TEMPORARY.iter().any(|place| folder.starts_with(place))
}
