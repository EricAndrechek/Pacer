//! Folders whose work waits for spare capacity on another login (`core/docs/gate.md`, H1).

use serde::Serialize;
use serde_json::Value;

use super::SettingValue;
use super::fields::{Fields, is_whole};
use crate::{Extras, Invalid};

/// Of one computer: a session in one of them, or in a folder inside one, works only while
/// another login than the one in use holds a reserve. Whoever names none is asked for nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SpareFolders {
    /// As somebody wrote them: whole, or from their home with `~/`.
    pub folders: Vec<String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl SettingValue for SpareFolders {
    fn read(value: &Value) -> Result<Self, Invalid> {
        let mut fields = Fields::of(value)?;
        Ok(Self {
            folders: fields.folders_or_of_home("folders")?,
            extras: fields.others(),
        })
    }
}

/// `folder` with the home it is said from.
pub fn at_home(folder: &str, home: &str) -> String {
    match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => folder.to_owned(),
    }
}

/// Whether `path` is `folder` or inside it, name by name, as the words say it: `.` and `..` are
/// followed in the words alone, and a link is a name as any other. A path that does not begin
/// at the top is in none. `any_case`: the disk takes `Work` and `work` for one folder.
pub fn is_inside(path: &str, folder: &str, any_case: bool) -> bool {
    let (Some(path), Some(folder)) = (names(path), names(folder)) else {
        return false;
    };
    let is_same =
        |(a, b): (&&str, &&str)| a == b || any_case && a.to_lowercase() == b.to_lowercase();
    path.len() >= folder.len() && path.iter().zip(&folder).all(is_same)
}

/// The names in a whole path, from the top.
fn names(path: &str) -> Option<Vec<&str>> {
    if !is_whole(path) {
        return None;
    }
    // Where a path begins with `/`, `\` is a letter as any other.
    let is_drive = !path.starts_with('/');
    let mut names = vec![];
    for name in path.split(|letter| letter == '/' || is_drive && letter == '\\') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop();
            }
            name => names.push(name),
        }
    }
    Some(names)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_folder_is_whole_or_from_home() {
        let read = |folders: Value| SpareFolders::read(&json!({ "folders": folders }));
        let folders = ["~", "~/acme", "/w/globex", "C:\\w\\acme"];
        assert_eq!(read(json!(folders)).unwrap().folders, folders);
        for wrong in ["acme", "./acme", "~sam/acme", "../acme"] {
            assert_eq!(
                read(json!(["/w/acme", wrong])).unwrap_err().to_string(),
                "folders has one that is not a whole path",
                "{wrong}"
            );
        }
        assert!(read(json!([""])).is_err());
        assert_eq!(read(json!([])).unwrap(), SpareFolders::default());
    }

    #[test]
    fn home_is_where_it_begins_with_a_tilde() {
        for (folder, at) in [
            ("~", "/Users/sam"),
            ("~/", "/Users/sam/"),
            ("~/acme", "/Users/sam/acme"),
            ("/w/~", "/w/~"),
            ("~sam", "~sam"),
        ] {
            assert_eq!(at_home(folder, "/Users/sam"), at);
        }
    }

    /// Name by name, never by the letters they begin with.
    #[test]
    fn a_folder_has_itself_and_what_is_inside() {
        for (path, folder, is_its) in [
            ("/a/b", "/a/b", true),
            ("/a/b/", "/a/b", true),
            ("/a/b", "/a/b/", true),
            ("/a/b/c/d", "/a/b", true),
            ("/a/bc", "/a/b", false),
            ("/a", "/a/b", false),
            ("/c/a/b", "/a/b", false),
            ("/a/b/../c", "/a/b", false),
            ("/a/c/../b/d", "/a/b", true),
            ("/a//b/./c", "/a/b", true),
            ("/../../a/b", "/a/b", true),
            ("/a/b", "/", true),
            ("b", "/a/b", false),
            ("", "/", false),
            ("/a/b", "", false),
            ("/a/b", "~/b", false),
            ("/a\\b/c", "/a", false),
            ("/A/b", "/a/B", false),
            ("C:\\w\\acme\\x", "C:/w/acme", true),
            ("C:\\w\\acmes", "C:\\w\\acme", false),
        ] {
            assert_eq!(is_inside(path, folder, false), is_its, "{path} {folder}");
        }
        assert!(is_inside("/Work/Äcme/x", "/work/äcme", true));
        assert!(!is_inside("/Work/Acmes", "/work/acme", true));
    }
}
