//! How a project is named: for Pacer, and for people.

use std::collections::BTreeMap;

use super::Project;
use crate::{ProjectId, RemoteAddress, WriterId};

const ADDRESS: &str = "git:";
const FOLDER: &str = "folder:";

/// Where agents, and many people, put worktrees inside a repository. Only for a
/// folder that is gone, when nobody can ask git any more.
const WORKTREES: [&str; 4] = [
    "/.claude/worktrees/",
    "/.worktrees/",
    "\\.claude\\worktrees\\",
    "\\.worktrees\\",
];

/// Where Claude Desktop keeps what its agents work in, a folder for each session.
const AGENT_SESSIONS: &str = "local-agent-mode-sessions";

/// And where an agent sees its own, inside the virtual machine that it runs in.
const IN_ITS_MACHINE: &str = "/sessions/";

/// The one project of all these folders. Their names are made up for each session and say
/// nothing to anybody. Called as the Mac app calls it, which is no path, so no folder has
/// the same name.
const AGENTS: &str = "Claude Desktop (agent)";

/// Second names of a server, for networks where the ordinary ssh port is shut.
const SAME_HOST: [(&str, &str); 4] = [
    ("www.github.com", "github.com"),
    ("ssh.github.com", "github.com"),
    ("altssh.gitlab.com", "gitlab.com"),
    ("altssh.bitbucket.org", "bitbucket.org"),
];

/// `None` when the address says nothing.
pub(super) fn at_address(writer: &WriterId, address: &RemoteAddress) -> Option<ProjectId> {
    let address = address.as_str();
    if address.starts_with('/') {
        return Some(in_folder(writer, address));
    }
    let (host, path) = address.split_once('/')?;
    let same = SAME_HOST.iter().find(|(second, _)| *second == host);
    let host = same.map_or(host, |(_, first)| first);
    // The big servers take any letter case in a path, and people type it as they
    // like. On one that does not, two repositories whose names differ only in
    // case would become one, which is far rarer.
    Some(ProjectId::new(format!(
        "{ADDRESS}{host}/{}",
        path.to_lowercase()
    )))
}

/// `/srv/app`, `/srv/app/.git` and `/srv/app.git` are ways to name one
/// repository, depending on who names it.
pub(super) fn in_folder(writer: &WriterId, path: &str) -> ProjectId {
    let path = without_git(path);
    let path = if path.is_empty() { "/" } else { path };
    ProjectId::new(format!("{FOLDER}{writer}:{path}"))
}

impl ProjectId {
    /// Whether it is named after where a repository comes from, and not a folder.
    pub fn is_address(&self) -> bool {
        self.as_str().starts_with(ADDRESS)
    }

    /// The machine and the folder it is named after, when it is.
    pub fn on_machine(&self) -> Option<(&str, &str)> {
        self.as_str().strip_prefix(FOLDER)?.split_once(':')
    }

    /// The path or the address in it.
    pub fn place(&self) -> &str {
        place(self)
    }

    /// Whether it is what agents of Claude Desktop did: in many folders, so in none.
    pub fn is_of_agents(&self) -> bool {
        self.on_machine().is_some_and(|(_, place)| place == AGENTS)
    }
}

fn without_git(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    path.trim_end_matches('/')
}

/// The folder a worktree that is gone belonged to, by the place it was in.
pub(super) fn outside_worktrees(folder: &str) -> &str {
    let inside = WORKTREES.iter().filter_map(|place| folder.find(place));
    match inside.min() {
        Some(end) if end > 0 => &folder[..end],
        _ => folder,
    }
}

/// A folder in a place for worktrees, in three: the folder around that place, the top of the
/// worktree, and where in it the folder is.
pub(super) fn in_worktree(folder: &str) -> Option<(&str, &str, &str)> {
    let around = outside_worktrees(folder);
    let rest = &folder[around.len()..];
    let place = WORKTREES.iter().find(|place| rest.starts_with(**place))?;
    let name = around.len() + place.len();
    let end = folder[name..].find(['/', '\\']);
    let end = end.map_or(folder.len(), |length| name + length);
    let inside = folder[end..].trim_start_matches(['/', '\\']);
    Some((around, &folder[..end], inside))
}

/// Whether an agent of Claude Desktop had `folder` for one session. Somebody can have a
/// folder of their own by the name that those have in the virtual machine, so that counts
/// only where nobody found it: `is_here` says that somebody did.
pub(super) fn is_of_an_agent(folder: &str, is_here: bool) -> bool {
    parts(folder).any(|part| part == AGENT_SESSIONS)
        || !is_here && folder.starts_with(IN_ITS_MACHINE)
}

pub(super) fn of_agents(writer: &WriterId) -> ProjectId {
    in_folder(writer, AGENTS)
}

/// The path or address in a name, without what is in front of it.
pub(super) fn place(name: &ProjectId) -> &str {
    match name.on_machine() {
        Some((_, path)) => path,
        None => name.as_str().strip_prefix(ADDRESS).unwrap_or(name.as_str()),
    }
}

/// The last part of each project's place. Where two are the same, both get one
/// more part in front, until they differ; the same path on two machines gets the
/// machine's name.
pub(super) fn distinct(
    all: &BTreeMap<ProjectId, Project>,
    machine: impl Fn(&str) -> String,
) -> BTreeMap<&ProjectId, String> {
    let mut names = BTreeMap::new();
    let mut open: Vec<_> = all.iter().collect();
    let mut length = 1;
    while !open.is_empty() {
        let mut same: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for (id, project) in open {
            let name = last_parts(&project.place, length);
            same.entry(name.to_lowercase())
                .or_default()
                .push((id, project, name));
        }
        open = Vec::new();
        for alike in same.into_values() {
            let whole = alike
                .iter()
                .all(|(_, it, _)| length >= parts(&it.place).count());
            if let [(id, _, name)] = &alike[..] {
                names.insert(*id, (*name).to_owned());
            } else if whole {
                for (id, _, name) in alike {
                    let name = match id.on_machine() {
                        Some((writer, _)) => format!("{name} on {}", machine(writer)),
                        None => name.to_owned(),
                    };
                    names.insert(id, name);
                }
            } else {
                open.extend(alike.into_iter().map(|(id, project, _)| (id, project)));
            }
        }
        length += 1;
    }
    names
}

fn parts(place: &str) -> impl Iterator<Item = &str> {
    place.split(['/', '\\']).filter(|part| !part.is_empty())
}

fn last_parts(place: &str, count: usize) -> &str {
    let skipped = parts(place).count().saturating_sub(count);
    match parts(place).nth(skipped) {
        // Where that part starts, so that what is between the parts stays.
        Some(first) if skipped > 0 => {
            let start = first.as_ptr() as usize - place.as_ptr() as usize;
            &place[start..]
        }
        _ => place,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn one_repository_has_one_name_however_it_is_written() {
        let name = |address: &str| {
            let name = at_address(&WriterId::new("w1"), &RemoteAddress::parse(address));
            name.map(|name| name.to_string())
        };
        for address in [
            "https://github.com/acme/app.git",
            "https://github.com/Acme/App/",
            "https://user:secret@github.com/acme/app",
            "git@github.com:acme/app.git",
            "git@GitHub.com:acme/app",
            "ssh://git@github.com:22/acme/app",
            "ssh://git@ssh.github.com:443/acme/app.git",
        ] {
            assert_eq!(
                name(address).as_deref(),
                Some("git:github.com/acme/app"),
                "{address}"
            );
        }
        for address in [
            "/srv/app",
            "/srv/app.git",
            "/srv/app/.git",
            "file:///srv/app/",
        ] {
            assert_eq!(
                name(address).as_deref(),
                Some("folder:w1:/srv/app"),
                "{address}"
            );
        }
        for address in ["", "../app", "~/app", "https://github.com/"] {
            assert_eq!(name(address), None, "{address}");
        }
    }

    #[test]
    fn a_worktree_that_is_gone_belonged_to_the_folder_around_it() {
        for (folder, around) in [
            ("/w/app/.worktrees/fix", "/w/app"),
            ("/w/app/.worktrees/fix/packages/api", "/w/app"),
            ("/w/app/.claude/worktrees/agent-1", "/w/app"),
            ("/w/app/.worktrees/fix/.claude/worktrees/agent-1", "/w/app"),
            ("/w/app/.worktrees", "/w/app/.worktrees"),
            ("/.worktrees/fix", "/.worktrees/fix"),
            ("/w/app/worktrees/fix", "/w/app/worktrees/fix"),
            ("/w/app-fix", "/w/app-fix"),
            ("C:\\w\\app\\.worktrees\\fix", "C:\\w\\app"),
        ] {
            assert_eq!(outside_worktrees(folder), around, "{folder}");
        }
    }

    #[test]
    fn a_name_is_as_long_as_it_takes_to_tell_two_apart() {
        let project = |id: &str| {
            let id = ProjectId::new(id);
            let place = place(&id).to_owned();
            let project = Project {
                names: BTreeSet::new(),
                temporary: false,
                place,
            };
            (id, project)
        };
        let all = BTreeMap::from(
            [
                "git:github.com/acme/site",
                "git:github.com/acme/app",
                "git:github.com/globex/app",
                "git:git.example/globex/app",
                "folder:w1:/w/notes",
                "folder:w2:/w/notes",
                "folder:w1:/tmp/notes",
                "folder:w1:/",
            ]
            .map(project),
        );
        let names = distinct(&all, |writer| format!("machine {writer}"));
        let names: Vec<_> = names
            .iter()
            .map(|(id, name)| (id.as_str(), name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("folder:w1:/", "/"),
                ("folder:w1:/tmp/notes", "/tmp/notes"),
                ("folder:w1:/w/notes", "/w/notes on machine w1"),
                ("folder:w2:/w/notes", "/w/notes on machine w2"),
                ("git:git.example/globex/app", "git.example/globex/app"),
                ("git:github.com/acme/app", "acme/app"),
                ("git:github.com/acme/site", "site"),
                ("git:github.com/globex/app", "github.com/globex/app"),
            ]
        );
    }
}
