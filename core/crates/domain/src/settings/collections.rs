//! Projects that somebody wants to look at together.

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, there};
use crate::{Extras, Invalid, ProjectId};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Collection {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
    /// The smallest is listed first.
    pub order: i64,
    /// Put in by hand.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectId>,
    /// Other collections, by id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inside: Vec<String>,
    /// Not in it, whatever else says that they are.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<ProjectId>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for Collection {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let projects = |ids: Vec<String>| ids.into_iter().map(ProjectId::new).collect();
        Ok(Self {
            name: there("name", fields.text("name")?)?,
            hex: fields.color("hex")?,
            order: fields.whole("order")?.unwrap_or(0),
            projects: projects(fields.texts("projects")?),
            inside: fields.texts("inside")?,
            except: projects(fields.texts("except")?),
            extras: fields.others(),
        })
    }
}

/// Folders of one computer whose projects belong to a collection.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CollectionFolders {
    pub folders: Vec<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for CollectionFolders {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        let folders = fields.texts("folders")?;
        if !folders.iter().all(|folder| is_whole(folder)) {
            return Err(Invalid {
                field: "folders",
                problem: "has one that is not a whole path",
            });
        }
        Ok(Self {
            folders,
            extras: fields.others(),
        })
    }
}

/// From the root on: `/w/acme`, `C:\w\acme`.
fn is_whole(path: &str) -> bool {
    let mut letters = path.chars();
    let drive = letters.next().is_some_and(|it| it.is_ascii_alphabetic());
    path.starts_with('/') || path.starts_with("\\\\") || drive && letters.next() == Some(':')
}

/// Whether a project in the folder `path` belongs to what `folder` says: that folder or one
/// inside it, or, with a `*` or `?`, every folder that is like it.
pub fn is_in(path: &str, folder: &str) -> bool {
    if folder.is_empty() {
        return false;
    }
    let (path, folder) = (without_end(path), without_end(folder));
    if folder.contains(['*', '?']) {
        return is_like(path, folder);
    }
    let rest = path.strip_prefix(folder);
    rest.is_some_and(|rest| rest.is_empty() || folder == "/" || rest.starts_with(SEPARATORS))
}

const SEPARATORS: [char; 2] = ['/', '\\'];

fn without_end(path: &str) -> &str {
    match path.trim_end_matches(SEPARATORS) {
        "" => "/",
        path => path,
    }
}

enum Piece {
    /// `**/`: any number of folders, or none.
    Folders,
    /// `**`
    Anything,
    /// `*`: any part of a name.
    Part,
    /// `?`: one letter of a name.
    Letter,
    This(char),
}

fn pieces(pattern: &str) -> Vec<Piece> {
    let mut pieces = vec![];
    let mut rest = pattern;
    while let Some(letter) = rest.chars().next() {
        let (piece, length) = match letter {
            '*' if rest.starts_with("**/") || rest.starts_with("**\\") => (Piece::Folders, 3),
            '*' if rest.starts_with("**") => (Piece::Anything, 2),
            '*' => (Piece::Part, 1),
            '?' => (Piece::Letter, 1),
            letter => (Piece::This(letter), letter.len_utf8()),
        };
        pieces.push(piece);
        rest = &rest[length..];
    }
    pieces
}

/// Goes through the pattern once, with all the places in the path that it can have come to by
/// then. To try one after the other would take for ever with a few stars.
fn is_like(path: &str, pattern: &str) -> bool {
    let path: Vec<char> = path.chars().collect();
    let mut reached = vec![false; path.len() + 1];
    reached[0] = true;
    for piece in pieces(pattern) {
        let mut next = vec![false; reached.len()];
        // Whether it began at a place before this one and can go on to it.
        let mut going_on = false;
        for place in 0..reached.len() {
            let letter = place.checked_sub(1).map(|last| path[last]);
            let ends_name = letter.is_some_and(|it| SEPARATORS.contains(&it));
            let after_last = letter.is_some() && reached[place - 1];
            next[place] = match piece {
                Piece::Folders => reached[place] || going_on && ends_name,
                Piece::Anything => reached[place] || going_on,
                Piece::Part => reached[place] || going_on && !ends_name,
                Piece::Letter => after_last && !ends_name,
                Piece::This(this) => after_last && letter == Some(this),
            };
            going_on = match piece {
                Piece::Folders => going_on || reached[place],
                _ => next[place],
            };
        }
        reached = next;
    }
    reached[path.len()]
}
