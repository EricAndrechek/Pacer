//! Where Claude Code keeps its transcripts.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fs, io};

use pacer_domain::AccountId;

/// What decides where they are. Passed in, so that nothing here depends on who is
/// running it.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`: these folders and no others, separated by commas.
    pub config_dir: Option<OsString>,
    /// `XDG_CONFIG_HOME`.
    pub xdg_config_home: Option<OsString>,
    /// Where programs keep what is theirs, on a system where it is known that Claude Desktop
    /// does too. Whatever `CLAUDE_CONFIG_DIR` says: Desktop does not go by it.
    pub apps: Option<PathBuf>,
    /// Folders in which somebody said that a Claude Desktop keeps what is its, on any system.
    pub desktops: Vec<PathBuf>,
}

/// A folder with transcripts in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Root {
    pub folder: PathBuf,
    /// Whether it is one project's, and not one with a folder for each.
    pub is_project: bool,
    /// Whose all of it is, where its place says that.
    pub account: Option<AccountId>,
}

impl Root {
    pub fn of_projects(folder: PathBuf) -> Self {
        Self {
            folder,
            is_project: false,
            account: None,
        }
    }
}

/// The projects that are kept elsewhere, with a link in their place in `projects`.
/// Where a link leads is read once, whatever leads to it, and not when it is part of
/// what is read anyway or has that in it: so there is no way round in a circle, and
/// nobody's whole home folder is searched.
pub fn linked(projects: &[PathBuf]) -> (Vec<Root>, u64) {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut unread = 0;
    let entries = projects
        .iter()
        .flat_map(fs::read_dir)
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_symlink()))
        .filter(|entry| !entry.file_name().as_encoded_bytes().starts_with(b"."));
    for entry in entries {
        match fs::canonicalize(entry.path()) {
            Ok(target) if target.is_dir() => {
                if !projects.iter().any(|projects| overlap(projects, &target)) {
                    found.push(target);
                }
            }
            Ok(_) => {}
            Err(error) => unread += u64::from(is_there(&error)),
        }
    }
    // One before what is in it.
    found.sort();
    let mut roots: Vec<Root> = Vec::new();
    for folder in found {
        if !roots.iter().any(|root| folder.starts_with(&root.folder)) {
            roots.push(Root {
                is_project: true,
                ..Root::of_projects(folder)
            });
        }
    }
    (roots, unread)
}

fn overlap(one: &Path, two: &Path) -> bool {
    one.starts_with(two) || two.starts_with(one)
}

/// Whether something that could not be read is there all the same. Between one look at a
/// folder and the next, files come and go.
pub fn is_there(error: &io::Error) -> bool {
    !matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

impl Places {
    /// The folders that Claude Code keeps everything in, there or not. Claude Code moved
    /// from `~/.claude` to `~/.config/claude` and back, so it can be both.
    pub(crate) fn folders(&self) -> Vec<PathBuf> {
        let given = |value: &Option<OsString>| value.clone().filter(|value| !value.is_empty());
        match given(&self.config_dir) {
            Some(list) => listed(&list),
            None => {
                let config = given(&self.xdg_config_home)
                    .map_or_else(|| self.home.join(".config"), PathBuf::from);
                vec![config.join("claude"), self.home.join(".claude")]
            }
        }
    }

    /// The one of them that a Claude Code which is started here uses, if that is certain: it
    /// takes what it is told as one folder, with every comma.
    pub(crate) fn in_use(&self) -> Option<PathBuf> {
        let is_named = self.config_dir.as_ref().is_some_and(|it| !it.is_empty());
        let mut folders = self.folders();
        let last = folders.pop();
        last.filter(|_| !is_named || folders.is_empty())
    }

    /// The folders with settings in them. The one that Claude Code makes is named also
    /// when it is not there: Claude Code may only be installed after Pacer.
    pub fn settings(&self) -> Vec<PathBuf> {
        let usual = self.home.join(".claude");
        let is_named = self.config_dir.as_ref().is_some_and(|it| !it.is_empty());
        let mut found: Vec<PathBuf> = Vec::new();
        let mut real = Vec::new();
        for folder in self.folders() {
            let place = fs::canonicalize(&folder);
            if !(is_named || folder == usual || folder.is_dir()) {
                continue;
            }
            // One folder by two names is changed once.
            let place = place.unwrap_or_else(|_| folder.clone());
            if !real.contains(&place) {
                real.push(place);
                found.push(folder);
            }
        }
        found
    }

    /// The folders that hold a folder for each project, as they are now. Each is named
    /// by its real path and is there once, however many names lead to it.
    pub(super) fn projects(&self) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = Vec::new();
        for folder in self.folders() {
            // Not a folder, or not there: a config folder without transcripts.
            let Ok(projects) = fs::canonicalize(folder.join("projects")) else {
                continue;
            };
            if projects.is_dir() && !found.contains(&projects) {
                found.push(projects);
            }
        }
        // One inside another would be read twice.
        let inside = |one: &Path| found.iter().any(|two| one != two && one.starts_with(two));
        let outermost = found.iter().filter(|folder| !inside(folder));
        outermost.cloned().collect()
    }
}

fn listed(list: &OsString) -> Vec<PathBuf> {
    match list.to_str() {
        Some(list) => {
            let folders = list.split(',').map(str::trim);
            folders
                .filter(|f| !f.is_empty())
                .map(PathBuf::from)
                .collect()
        }
        // Not text, so there is no telling a comma from a part of a name.
        None => vec![PathBuf::from(list)],
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Folder;
    use super::*;

    fn places(home: &Folder) -> Places {
        Places {
            home: home.path().to_owned(),
            ..Places::default()
        }
    }

    #[test]
    fn both_default_places_are_read_when_both_are_there() {
        let home = Folder::new();
        assert!(places(&home).projects().is_empty());
        let old = home.folder(".claude/projects");
        assert_eq!(places(&home).projects(), std::slice::from_ref(&old));
        let new = home.folder(".config/claude/projects");
        assert_eq!(places(&home).projects(), [new, old.clone()]);

        let elsewhere = home.folder("elsewhere/claude/projects");
        let moved = Places {
            xdg_config_home: Some(home.path().join("elsewhere").into()),
            ..places(&home)
        };
        assert_eq!(moved.projects(), [elsewhere, old]);
    }

    #[test]
    fn settings_are_where_claude_code_has_or_will_have_them() {
        let home = Folder::new();
        let usual = home.path().join(".claude");
        assert_eq!(places(&home).settings(), std::slice::from_ref(&usual));
        let other = home.folder(".config/claude");
        assert_eq!(places(&home).settings(), [other, usual]);
        let named = Places {
            config_dir: Some("/nonexistent/one,/nonexistent/two,/nonexistent/one".into()),
            ..places(&home)
        };
        let names = ["/nonexistent/one", "/nonexistent/two"].map(PathBuf::from);
        assert_eq!(named.settings(), names);
    }

    #[cfg(unix)]
    #[test]
    fn settings_by_two_names_are_changed_once() {
        let home = Folder::new();
        home.folder(".claude");
        home.folder(".config");
        home.link(".claude", ".config/claude");
        assert_eq!(places(&home).settings().len(), 1);
    }

    #[test]
    fn a_config_folder_without_projects_is_none() {
        let home = Folder::new();
        home.folder(".claude");
        home.file(".config/claude/projects", "a file");
        assert!(places(&home).projects().is_empty());
    }

    #[test]
    fn the_variable_is_the_only_place_when_set() {
        let home = Folder::new();
        home.folder(".claude/projects");
        let (one, two) = (home.folder("one/projects"), home.folder("two/projects"));
        let set = |value: String| Places {
            config_dir: Some(value.into()),
            ..places(&home)
        };
        let at = |name: &str| home.path().join(name).display().to_string();
        assert_eq!(set(at("one")).projects(), std::slice::from_ref(&one));
        assert_eq!(
            set(format!(" {}, ,{},{} ", at("one"), at("two"), at("one"))).projects(),
            [one, two]
        );
        // Wrong is not the same as unset: falling back would give other totals.
        assert!(set(at("missing")).projects().is_empty());
        assert_eq!(set(String::new()).projects().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_with_two_names_is_read_once() {
        let home = Folder::new();
        let real = home.folder("disk/claude/projects");
        home.folder(".config");
        home.link("disk/claude", ".claude");
        home.link("disk/claude", ".config/claude");
        assert_eq!(places(&home).projects(), std::slice::from_ref(&real));

        home.folder("disk/claude/projects/inner/projects");
        let nested = Places {
            config_dir: Some(
                format!(
                    "{},{}",
                    real.join("inner").display(),
                    home.path().join(".claude").display()
                )
                .into(),
            ),
            ..places(&home)
        };
        assert_eq!(nested.projects(), [real]);
    }
}
