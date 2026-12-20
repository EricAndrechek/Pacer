//! Where in its project a folder is.

use super::{in_time, is_here, name, was_there};
use crate::FolderObservation;

/// A folder, as a part of the project it belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inside {
    /// Below the top of its checkout, and so the same in each worktree; empty at the top.
    pub subfolder: String,
    /// The same folder in the repository itself, or in the folder that is the project.
    /// Empty where the project is in no place.
    pub path: String,
    /// The top of the worktree that it is in, when it is in one.
    pub worktree: Option<String>,
}

impl Inside {
    /// From looks at that folder alone, in any order.
    pub fn of(folder: &str, looks: &[&FolderObservation]) -> Self {
        let looks = in_time(looks);
        if name::is_of_an_agent(folder, looks.iter().any(|it| is_here(it))) {
            return Self::default();
        }
        let newest = || looks.iter().rev();
        let seen = newest().filter(|it| was_there(it));
        if let Some(it) = { seen }.find_map(|it| it.repository.as_ref()) {
            let worktree = (it.top != it.main).then(|| it.top.clone());
            return Self::at(&it.main, &it.subpath, worktree);
        }
        if looks.iter().any(|it| was_there(it)) {
            return Self::at(folder, "", None);
        }
        // Gone before anybody looked. What stood around it then can still be there.
        let around = newest().find_map(|it| it.repository.as_ref());
        if let Some(it) = around.filter(|it| it.top != it.main) {
            return Self::at(&it.main, &it.subpath, Some(it.top.clone()));
        }
        match (name::in_worktree(folder), around) {
            (Some((main, top, inside)), _) => Self::at(main, inside, Some(top.to_owned())),
            (None, Some(it)) => Self::at(&it.main, &it.subpath, None),
            (None, None) => Self::at(folder, "", None),
        }
    }

    fn at(main: &str, subfolder: &str, worktree: Option<String>) -> Self {
        let between = if main.contains('/') || !main.contains('\\') {
            "/"
        } else {
            "\\"
        };
        let path = match subfolder {
            "" => main.to_owned(),
            inside => format!("{}{between}{inside}", main.trim_end_matches(between)),
        };
        Self {
            subfolder: subfolder.to_owned(),
            path,
            worktree,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Extras, FolderState, ProviderId, Repository, UtcMs, WriterId};

    fn look(
        at: i64,
        folder: &str,
        state: FolderState,
        checkout: Option<[&str; 3]>,
    ) -> FolderObservation {
        FolderObservation {
            provider: ProviderId::new("agent"),
            writer: WriterId::new("w1"),
            at: UtcMs(at),
            folder: folder.to_owned(),
            state,
            temporary: false,
            repository: checkout.map(|[main, top, subpath]| Repository {
                main: main.to_owned(),
                top: top.to_owned(),
                subpath: subpath.to_owned(),
                ..Repository::default()
            }),
            extras: Extras::default(),
        }
    }

    fn inside(folder: &str, looks: &[FolderObservation]) -> (String, String, Option<String>) {
        let looks: Vec<_> = looks.iter().collect();
        let Inside {
            subfolder,
            path,
            worktree,
        } = Inside::of(folder, &looks);
        (subfolder, path, worktree)
    }

    fn is(subfolder: &str, path: &str, worktree: Option<&str>) -> (String, String, Option<String>) {
        (
            subfolder.to_owned(),
            path.to_owned(),
            worktree.map(str::to_owned),
        )
    }

    #[test]
    fn a_folder_is_at_the_same_place_in_the_repository_and_in_its_worktrees() {
        let seen = |folder: &str, checkout| {
            inside(
                folder,
                &[look(1, folder, FolderState::Repository, Some(checkout))],
            )
        };
        assert_eq!(
            seen("/w/app", ["/w/app", "/w/app", ""]),
            is("", "/w/app", None)
        );
        assert_eq!(
            seen("/w/app/web/api", ["/w/app", "/w/app", "web/api"]),
            is("web/api", "/w/app/web/api", None)
        );
        assert_eq!(
            seen("/w/app-two/web/api", ["/w/app", "/w/app-two", "web/api"]),
            is("web/api", "/w/app/web/api", Some("/w/app-two"))
        );
        assert_eq!(
            seen("C:\\w\\app\\web", ["C:\\w\\app", "C:\\w\\app", "web"]),
            is("web", "C:\\w\\app\\web", None)
        );
    }

    #[test]
    fn what_it_was_counts_when_it_is_gone() {
        let folder = "/w/app-two/web";
        let looks = [
            look(
                1,
                folder,
                FolderState::Repository,
                Some(["/w/app", "/w/app-two", "web"]),
            ),
            look(2, folder, FolderState::Gone, None),
        ];
        assert_eq!(
            inside(folder, &looks),
            is("web", "/w/app/web", Some("/w/app-two"))
        );
    }

    #[test]
    fn one_that_was_gone_before_anybody_looked_goes_by_where_it_was() {
        let folder = "/w/app/.claude/worktrees/fix/web/api";
        let expected = is(
            "web/api",
            "/w/app/web/api",
            Some("/w/app/.claude/worktrees/fix"),
        );
        assert_eq!(inside(folder, &[]), expected);
        let around = Some(["/w/app", "/w/app", ".claude/worktrees/fix/web/api"]);
        assert_eq!(
            inside(folder, &[look(1, folder, FolderState::Gone, around)]),
            expected
        );
        // The worktree is still there, and only the folder in it is not.
        let around = Some(["/w/app", "/w/app/.claude/worktrees/fix", "web/api"]);
        assert_eq!(
            inside(folder, &[look(1, folder, FolderState::Gone, around)]),
            expected
        );

        let folder = "/w/app/old";
        let around = Some(["/w/app", "/w/app", "old"]);
        assert_eq!(
            inside(folder, &[look(1, folder, FolderState::Gone, around)]),
            is("old", "/w/app/old", None)
        );
        assert_eq!(
            inside("/w/app/.worktrees/fix", &[]),
            is("", "/w/app", Some("/w/app/.worktrees/fix"))
        );
    }

    #[test]
    fn one_in_no_repository_is_a_project_of_its_own() {
        let notes = look(1, "/w/notes", FolderState::Plain, None);
        assert_eq!(inside("/w/notes", &[notes]), is("", "/w/notes", None));
        assert_eq!(inside("/w/notes", &[]), is("", "/w/notes", None));
        let agent = "/u/local-agent-mode-sessions/a/b/c";
        assert_eq!(inside(agent, &[]), is("", "", None));
    }
}
