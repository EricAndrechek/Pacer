//! Where Claude Code keeps its transcripts.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// What decides where they are. Passed in, so that nothing here depends on who is
/// running it.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`: these folders and no others, separated by commas.
    pub config_dir: Option<OsString>,
    /// `XDG_CONFIG_HOME`.
    pub xdg_config_home: Option<OsString>,
}

impl Places {
    /// The folders that hold a folder for each project, as they are now. Claude
    /// Code moved from `~/.claude` to `~/.config/claude` and back, so both are
    /// read when both are there. Each is named by its real path and is there once,
    /// however many names lead to it.
    pub(super) fn projects(&self) -> Vec<PathBuf> {
        let given = |value: &Option<OsString>| value.clone().filter(|value| !value.is_empty());
        let folders = match given(&self.config_dir) {
            Some(list) => listed(&list),
            None => {
                let config = given(&self.xdg_config_home)
                    .map_or_else(|| self.home.join(".config"), PathBuf::from);
                vec![config.join("claude"), self.home.join(".claude")]
            }
        };
        let mut found: Vec<PathBuf> = Vec::new();
        for folder in folders {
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
