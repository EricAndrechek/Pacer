use proptest::prelude::*;

use super::*;
use crate::{Extras, ProviderId, Remote, RemoteAddress, Repository};

/// One look, written as short as a table needs it. `main` is the checkout and
/// `folder` anywhere in it; no `main`, no repository.
#[derive(Debug, Clone)]
struct See {
    at: i64,
    machine: &'static str,
    folder: String,
    main: Option<String>,
    remotes: Vec<(&'static str, &'static str)>,
    commits: Vec<&'static str>,
    made: Option<i64>,
    state: FolderState,
    temporary: bool,
}

fn see(at: i64, folder: &str) -> See {
    See {
        at,
        machine: "w1",
        folder: folder.into(),
        main: None,
        remotes: Vec::new(),
        commits: Vec::new(),
        made: None,
        state: FolderState::Plain,
        temporary: false,
    }
}

impl See {
    fn on(mut self, machine: &'static str) -> Self {
        self.machine = machine;
        self
    }

    /// A checkout at its top, with one address or none.
    fn repo(self, address: &'static str, commits: &[&'static str]) -> Self {
        let main = self.folder.clone();
        self.of(&main, address, commits)
    }

    fn of(mut self, main: &str, address: &'static str, commits: &[&'static str]) -> Self {
        self.main = Some(main.into());
        self.remotes
            .extend((!address.is_empty()).then_some(("origin", address)));
        self.commits = commits.to_vec();
        self.state = FolderState::Repository;
        self
    }

    fn also(mut self, name: &'static str, address: &'static str) -> Self {
        self.remotes.push((name, address));
        self
    }

    fn made(mut self, at: i64) -> Self {
        self.made = Some(at);
        self
    }

    fn gone(mut self) -> Self {
        self.state = FolderState::Gone;
        self
    }

    fn look(&self) -> FolderObservation {
        FolderObservation {
            provider: ProviderId::new("agent"),
            writer: WriterId::new(self.machine),
            at: UtcMs(self.at),
            folder: self.folder.clone(),
            state: self.state.clone(),
            temporary: self.temporary,
            repository: self.main.as_ref().map(|main| Repository {
                main: main.clone(),
                top: main.clone(),
                remotes: self
                    .remotes
                    .iter()
                    .map(|(name, address)| Remote {
                        name: (*name).to_owned(),
                        address: RemoteAddress::parse(address),
                        extras: Extras::default(),
                    })
                    .collect(),
                first_commits: self.commits.iter().map(|it| (*it).to_owned()).collect(),
                made: self.made.map(UtcMs),
                ..Repository::default()
            }),
            extras: Extras::default(),
        }
    }
}

const ACME: &str = "https://github.com/acme/app.git";
const ACME_NEW: &str = "git@github.com:acme/app2.git";
const ACME_NEWER: &str = "git@github.com:acme/app3.git";
const GLOBEX: &str = "https://github.com/globex/app";
/// Names a server and no repository.
const UNREADABLE: &str = "https://github.com/";

fn id(name: &str) -> ProjectId {
    ProjectId::new(name)
}

fn choice(project: &str, other: &str, one: bool, at: i64) -> ProjectChoice {
    ProjectChoice {
        pair: ProjectPair {
            project: id(project),
            other: id(other),
            one,
            extras: Extras::default(),
        },
        at: UtcMs(at),
    }
}

/// What each project is shown as, with the names in it.
type Groups = Vec<(String, Vec<String>)>;

fn worked_out(sees: &[See], choices: &[ProjectChoice]) -> (Groups, Vec<(String, String, Why)>) {
    let looks: Vec<_> = sees.iter().map(See::look).collect();
    let projects = Projects::new(&looks.iter().collect::<Vec<_>>(), &[], choices);
    let groups = projects.all().iter().map(|(shown, project)| {
        let names = project.names.iter().map(ToString::to_string);
        (shown.to_string(), names.collect())
    });
    let suggestions = projects.suggestions().iter().map(|it| {
        let (project, other) = (it.project.to_string(), it.other.to_string());
        (project, other, it.why)
    });
    (groups.collect(), suggestions.collect())
}

struct Case {
    what: &'static str,
    seen: Vec<See>,
    /// What the projects are shown as. Anything else seen is in one of them.
    projects: &'static [&'static str],
    suggestions: &'static [(&'static str, &'static str, Why)],
}

const A: &str = "git:github.com/acme/app";
const A2: &str = "git:github.com/acme/app2";
const A3: &str = "git:github.com/acme/app3";
const G: &str = "git:github.com/globex/app";

#[test]
#[allow(clippy::too_many_lines)] // a table
fn which_folders_are_one_project() {
    let case = |what, seen, projects, suggestions| Case {
        what,
        seen,
        projects,
        suggestions,
    };
    for case in [
        case(
            "one repository cloned twice, on two machines, by two logins",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/other").repo("git@github.com:acme/app", &["c1"]),
                see(3, "/home/x/app")
                    .on("w2")
                    .repo("https://u:pw@github.com/Acme/App", &[]),
            ],
            &[A],
            &[],
        ),
        case(
            "a worktree and a subfolder, with no address",
            vec![
                see(1, "/w/app").repo("", &["c1"]),
                see(2, "/w/app/api").of("/w/app", "", &["c1"]),
                see(3, "/w/app-fix").of("/w/app", "", &["c1"]),
            ],
            &["folder:w1:/w/app"],
            &[],
        ),
        case(
            "a worktree whose main checkout had an address, seen when that was gone",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app-fix").of("/w/app", "", &[]),
            ],
            &[A],
            &[],
        ),
        case(
            "no repository: each folder is its own project, whatever it is called",
            vec![
                see(1, "/w/app"),
                see(2, "/v/app"),
                see(3, "/w/app").on("w2"),
            ],
            &["folder:w1:/v/app", "folder:w1:/w/app", "folder:w2:/w/app"],
            &[],
        ),
        case(
            "a parent folder of two repositories",
            vec![
                see(1, "/w"),
                see(2, "/w/app").repo(ACME, &["c1"]),
                see(3, "/w/lib").repo(GLOBEX, &["c2"]),
            ],
            &["folder:w1:/w", A, G],
            &[],
        ),
        case(
            "renamed in place; a clone elsewhere still has the old address",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").repo(ACME_NEW, &["c1"]),
                see(3, "/home/x/app").on("w2").repo(ACME, &["c1"]),
            ],
            &[A2],
            &[],
        ),
        case(
            "renamed twice; one checkout missed the name in between",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").repo(ACME_NEW, &["c1"]),
                see(3, "/w/app").repo(ACME_NEWER, &["c1"]),
                see(1, "/w/app").on("w2").repo(ACME, &["c1"]),
                see(4, "/w/app").on("w2").repo(ACME_NEWER, &["c1"]),
            ],
            &[A3],
            &[],
        ),
        case(
            "renamed, and renamed back",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").repo(ACME_NEW, &["c1"]),
                see(3, "/w/app").repo(ACME, &["c1"]),
            ],
            &[A],
            &[],
        ),
        case(
            "the address changed while only worktrees on two unrelated branches were used",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app-pages").of("/w/app", ACME, &["pages"]),
                see(3, "/w/app").repo(ACME_NEW, &["c1"]),
            ],
            &[A2],
            &[],
        ),
        case(
            "renamed and cloned again: nothing shows it was not a fork",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app2").repo(ACME_NEW, &["c1", "c0"]),
            ],
            &[A, A2],
            &[(A, A2, Why::SameStart)],
        ),
        case(
            "forked in place: the old address stays as another remote",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app")
                    .repo(GLOBEX, &["c1"])
                    .also("upstream", ACME),
            ],
            &[A, G],
            &[(A, G, Why::Fork)],
        ),
        case(
            "a template that two projects were started from",
            vec![
                see(1, "/w/one").repo(ACME, &["c1"]),
                see(2, "/w/one").repo(ACME_NEW, &["c1"]),
                see(1, "/w/two").repo(ACME, &["c1"]),
                see(2, "/w/two").repo(ACME_NEWER, &["c1"]),
            ],
            &[A, A2, A3],
            &[
                (A, A2, Why::Copied),
                (A, A3, Why::Copied),
                (A2, A3, Why::SameStart),
            ],
        ),
        case(
            "the address changed, and the first commits are not known",
            vec![
                see(1, "/w/app").repo(ACME, &[]),
                see(2, "/w/app").repo(ACME_NEW, &["c1"]),
            ],
            &[A, A2],
            &[(A, A2, Why::Unchecked)],
        ),
        case(
            "another repository in the same folder",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").repo(GLOBEX, &["c2"]),
            ],
            &[A, G],
            &[],
        ),
        case(
            "renamed in place, and how it began is not known",
            vec![
                see(1, "/w/app").repo(ACME, &[]).made(0),
                see(2, "/w/app").repo(ACME_NEW, &[]).made(0),
            ],
            &[A2],
            &[],
        ),
        case(
            "renamed while a worktree was on a branch that began by itself",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]).made(0),
                see(2, "/w/app-pages")
                    .of("/w/app", ACME_NEW, &["pages"])
                    .made(0),
            ],
            &[A2],
            &[],
        ),
        case(
            "removed, and a fork cloned in its place",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]).made(0),
                see(4, "/w/app").repo(GLOBEX, &["c1"]).made(3),
            ],
            &[A, G],
            &[(A, G, Why::SameStart)],
        ),
        case(
            "one without an address, and another repository in its place",
            vec![
                see(1, "/w/app").repo("", &[]).made(0),
                see(4, "/w/app").repo(GLOBEX, &[]).made(3),
            ],
            &["folder:w1:/w/app", G],
            &[],
        ),
        case(
            "a repository that got its address later keeps what came before",
            vec![
                see(1, "/w/app").repo("", &["c1"]),
                see(2, "/w/app").repo(ACME, &["c1"]),
            ],
            &[A],
            &[],
        ),
        case(
            "a folder before and after git init",
            vec![see(1, "/w/app"), see(2, "/w/app").repo("", &[])],
            &["folder:w1:/w/app"],
            &[],
        ),
        case(
            "copied to another folder and machine, never with an address",
            vec![
                see(1, "/w/app").repo("", &["c1"]),
                see(2, "/w/moved").repo("", &["c1"]),
                see(3, "/w/app").on("w2").repo("", &["c1"]),
            ],
            &["folder:w2:/w/app"],
            &[],
        ),
        case(
            "two such copies, given different addresses",
            vec![
                see(1, "/w/one").repo("", &["c1"]),
                see(1, "/w/two").repo("", &["c1"]),
                see(2, "/w/one").repo(ACME, &["c1"]),
                see(2, "/w/two").repo(GLOBEX, &["c1"]),
            ],
            &[A, G],
            &[(A, G, Why::SameStart)],
        ),
        case(
            "a copy without an address could be the start of something new",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/new").repo("", &["c1"]),
            ],
            &["folder:w1:/w/new", A],
            &[("folder:w1:/w/new", A, Why::SameStart)],
        ),
        case(
            "a clone of a folder on this disk",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/copy").repo("/w/app/.git", &["c1"]),
            ],
            &[A],
            &[],
        ),
        case(
            "a clone of a folder on this disk that became something else",
            vec![
                see(1, "/w/template").repo("", &["c1"]),
                see(2, "/w/app").repo("/w/template", &["c1"]),
                see(3, "/w/app").repo(ACME, &["c1"]),
            ],
            &["folder:w1:/w/template", A],
            &[("folder:w1:/w/template", A, Why::SameStart)],
        ),
        case(
            "worktrees that were gone, by the place they were in",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app/.worktrees/fix/api").gone(),
                see(2, "/w/lib/.claude/worktrees/agent-1").gone(),
                see(2, "/w/old").gone(),
            ],
            &["folder:w1:/w/lib", "folder:w1:/w/old", A],
            &[],
        ),
        case(
            "addresses that cannot be read have nothing in common",
            vec![
                see(1, "/w/app").repo(UNREADABLE, &["c1"]),
                see(2, "/w/lib").repo(UNREADABLE, &["c2"]),
                see(3, "/w/fork")
                    .repo(UNREADABLE, &["c3"])
                    .also("upstream", GLOBEX),
            ],
            &["folder:w1:/w/app", "folder:w1:/w/fork", "folder:w1:/w/lib"],
            &[],
        ),
        case(
            "an address that can no longer be read was not changed",
            vec![
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").repo(UNREADABLE, &["c1"]),
                see(3, "/w/app").repo(ACME_NEW, &["c1"]),
            ],
            &[A2],
            &[],
        ),
        case(
            "no remote called origin, and one that cannot be read",
            vec![
                see(1, "/w/app")
                    .repo("", &["c1"])
                    .also("a", UNREADABLE)
                    .also("hub", ACME),
            ],
            &[A],
            &[],
        ),
        case(
            "a folder of checkouts is a repository itself, and one of them is gone",
            vec![
                see(1, "/w").repo("", &["c0"]),
                see(1, "/w/app").repo(ACME, &["c1"]),
                see(2, "/w/app").of("/w", "", &["c0"]).gone(),
                see(2, "/w/app/api").of("/w", "", &["c0"]).gone(),
            ],
            &["folder:w1:/w", A],
            &[],
        ),
        case(
            "no remote called origin",
            vec![
                see(1, "/w/app")
                    .repo("", &["c1"])
                    .also("work", GLOBEX)
                    .also("hub", ACME),
            ],
            &[A],
            &[],
        ),
    ] {
        let (projects, suggestions) = worked_out(&case.seen, &[]);
        let projects: Vec<_> = projects.iter().map(|(shown, _)| shown.as_str()).collect();
        let suggestions: Vec<_> = suggestions
            .iter()
            .map(|(a, b, why)| (a.as_str(), b.as_str(), *why))
            .collect();
        assert_eq!(projects, case.projects, "{}", case.what);
        assert_eq!(suggestions, case.suggestions, "{}", case.what);
    }
}

#[test]
fn the_projects_of_one_folder() {
    const ALWAYS: i64 = i64::MIN;
    let app = "/w/app";
    let one = |project| vec![(ALWAYS, project)];
    for (what, seen, expected) in [
        ("never looked at", vec![], one("folder:w1:/w/app")),
        (
            "another repository, cloned there since: from then on",
            vec![
                see(10, app).repo(ACME, &["c1"]).made(1),
                see(20, app).repo(ACME_NEW, &["c1"]).made(1),
                see(50, app).repo(GLOBEX, &["c2"]).made(40),
            ],
            vec![(ALWAYS, A2), (40, G)],
        ),
        (
            "moved there, so it is not known since when: from when it was seen",
            vec![
                see(10, app).repo(ACME, &["c1"]).made(5),
                see(50, app).repo(GLOBEX, &["c2"]).made(2),
            ],
            vec![(ALWAYS, A), (50, G)],
        ),
        (
            "told apart by how they began, when git did not say when",
            vec![
                see(10, app).repo(ACME, &["c1"]),
                see(50, app).repo(GLOBEX, &["c2"]),
            ],
            vec![(ALWAYS, A), (50, G)],
        ),
        (
            "they took turns",
            vec![
                see(10, app).repo(ACME, &["c1"]).made(1),
                see(50, app).repo(GLOBEX, &["c1"]).made(40),
                see(90, app).repo(ACME, &["c1"]).made(80),
            ],
            vec![(ALWAYS, A), (40, G), (80, A)],
        ),
        (
            "cloned again",
            vec![
                see(10, app).repo(ACME, &["c1"]).made(1),
                see(50, app).repo(ACME, &["c1"]).made(40),
            ],
            one(A),
        ),
        (
            "no repository for a while, then the same one",
            vec![
                see(10, app),
                see(20, app).repo("", &[]).made(15),
                see(30, app),
                see(50, app).repo(ACME, &["c1"]).made(15),
            ],
            one(A),
        ),
        (
            "renamed: the last address",
            vec![
                see(2, app).repo(ACME_NEW, &["c1"]),
                see(1, app).repo(ACME, &["c1"]),
            ],
            one(A2),
        ),
        (
            "its address was taken away",
            vec![
                see(1, app).repo(ACME, &["c1"]),
                see(2, app).repo("", &["c1"]),
            ],
            one(A),
        ),
        (
            "another repository, without an address, took its place",
            vec![
                see(1, app).repo(ACME, &["c1"]),
                see(2, app).repo("", &["c2"]),
            ],
            vec![(ALWAYS, A), (2, "folder:w1:/w/app")],
        ),
        (
            "it was a repository, and is gone",
            vec![see(1, app).repo(ACME, &["c1"]), see(2, app).gone()],
            one(A),
        ),
        (
            "a clone inside another checkout, seen again when only that was left",
            vec![
                see(1, app).repo(ACME, &["c1"]),
                see(2, app).of("/w", GLOBEX, &["c2"]).gone(),
            ],
            one(A),
        ),
        (
            "gone when first seen, but the checkout it lay in is there",
            vec![see(1, app).of("/w", GLOBEX, &["c2"]).gone()],
            one(G),
        ),
    ] {
        let looks: Vec<_> = seen.iter().map(See::look).collect();
        let looks: Vec<_> = looks.iter().collect();
        let projects = projects_of(&WriterId::new("w1"), app, &looks);
        let projects: Vec<_> = projects
            .iter()
            .map(|(at, it)| (at.0, it.as_str()))
            .collect();
        assert_eq!(projects, expected, "{what}");
    }
}

#[test]
fn what_agents_of_claude_desktop_work_in_is_one_project() {
    const AGENTS: &str = "folder:w1:Claude Desktop (agent)";
    let kept =
        "/Users/sam/Library/Application Support/Claude/local-agent-mode-sessions/u/o/local_1";
    let outputs = format!("{kept}/outputs");
    let there = |folder: &str| vec![see(1, folder)];
    let gone = |folder: &str| vec![see(1, folder).gone()];
    for (what, folder, seen, project) in [
        ("in its machine", "/sessions/quiet-otter", vec![], AGENTS),
        (
            "which is not on this computer",
            "/sessions/quiet-otter/mnt/outputs",
            gone("/sessions/quiet-otter/mnt/outputs"),
            AGENTS,
        ),
        (
            "a folder of somebody's own by that name",
            "/sessions/app",
            there("/sessions/app"),
            "folder:w1:/sessions/app",
        ),
        (
            "what is gone of a repository of their own",
            "/sessions/app/.worktrees/x",
            vec![
                see(1, "/sessions/app/.worktrees/x")
                    .of("/sessions/app", ACME, &["c1"])
                    .gone(),
            ],
            A,
        ),
        ("where Desktop keeps it", &outputs, there(&outputs), AGENTS),
        ("gone since", &outputs, gone(&outputs), AGENTS),
        (
            "only like it",
            "/w/sessions/x",
            vec![],
            "folder:w1:/w/sessions/x",
        ),
    ] {
        let looks: Vec<_> = seen.iter().map(See::look).collect();
        let looks: Vec<_> = looks.iter().collect();
        let projects = projects_of(&WriterId::new("w1"), folder, &looks);
        assert_eq!(projects, [(UtcMs(i64::MIN), id(project))], "{what}");
        // Looks at it make no other project of it.
        let all = Projects::new(&looks, &[id(project)], &[]);
        assert_eq!(all.all().len(), 1, "{what}");
    }
    // What one of them cloned has a project of its own elsewhere, and stays that.
    let clone = see(1, &outputs).repo(ACME, &["c1"]).look();
    let app = see(1, "/w/app").repo(ACME, &["c1"]).look();
    let projects = Projects::new(&[&clone, &app], &[id(AGENTS), id(A)], &[]);
    assert_eq!(projects.all().len(), 2);
    assert!(projects.suggestions().is_empty());
    let held = [id(AGENTS), id("folder:w1:/w/app")];
    let projects = Projects::new(&[], &held, &[]);
    let names = projects.display_names(|_| None, str::to_owned);
    assert_eq!(names[&held[0]], "Claude Desktop (agent)");
}

#[test]
fn the_persons_word_wins_and_can_be_taken_back() {
    let renamed = [
        see(1, "/w/app").repo(ACME, &["c1"]),
        see(2, "/w/app").repo(ACME_NEW, &["c1"]),
        see(3, "/w/notes"),
    ];
    let shown = |sees: &[See], choices: &[ProjectChoice]| {
        let (projects, suggestions) = worked_out(sees, choices);
        assert!(suggestions.is_empty(), "{suggestions:?}");
        projects
            .into_iter()
            .map(|(shown, _)| shown)
            .collect::<Vec<_>>()
    };
    let notes = "folder:w1:/w/notes";
    assert_eq!(shown(&renamed, &[]), [notes, A2]);
    // Two that Pacer had made one stay two, also after another rename.
    let apart = choice(A, A2, false, 10);
    assert_eq!(
        shown(&renamed, std::slice::from_ref(&apart)),
        [notes, A, A2]
    );
    let mut later = renamed.to_vec();
    later.push(see(20, "/w/app").repo(ACME_NEWER, &["c1"]));
    assert_eq!(shown(&later, std::slice::from_ref(&apart)), [notes, A, A3]);
    // The later word stands, whatever order they are given in.
    let one = choice(A2, A, true, 11);
    assert_eq!(shown(&renamed, &[one.clone(), apart.clone()]), [notes, A]);
    assert_eq!(shown(&renamed, &[apart, one]), [notes, A]);

    // Merged by hand, with nothing in common. The last one named is shown.
    let chain = [choice(notes, A, true, 5), choice(A2, G, true, 4)];
    assert_eq!(shown(&renamed, &chain), [G]);
}

#[test]
fn a_merged_folder_does_not_take_its_next_content_along() {
    let mut sees = vec![
        see(1, "/w/new").repo(ACME, &["c1"]),
        see(1, "/w/old").gone(),
    ];
    let merged = [choice("folder:w1:/w/old", A, true, 2)];
    assert_eq!(worked_out(&sees, &merged).0.len(), 1);
    sees.push(see(3, "/w/old").repo(GLOBEX, &["c2"]));
    let (projects, _) = worked_out(&sees, &merged);
    let shown: Vec<_> = projects.iter().map(|(shown, _)| shown.as_str()).collect();
    assert_eq!(shown, [A, G]);
}

#[test]
fn an_answered_suggestion_does_not_come_back() {
    let mut sees = vec![
        see(1, "/w/app").repo(ACME, &["c1"]),
        see(2, "/w/fork").repo(GLOBEX, &["c1"]),
    ];
    assert_eq!(worked_out(&sees, &[]).1.len(), 1);
    let apart = [choice(G, A, false, 3)];
    sees.push(see(4, "/w/fork-again").repo(GLOBEX, &["c1"]));
    sees.push(see(4, "/home/x/app").on("w2").repo(ACME, &["c1"]));
    assert!(worked_out(&sees, &apart).1.is_empty());
}

#[test]
fn what_is_only_in_temporary_folders_is_marked_and_not_asked_about() {
    let mut copy = see(2, "/tmp/copy").repo(GLOBEX, &["c1"]);
    copy.temporary = true;
    let looks = [see(1, "/w/app").repo(ACME, &["c1"]).look(), copy.look()];
    let projects = Projects::new(&looks.each_ref(), &[], &[]);
    let temporary: Vec<_> = projects.all().values().map(|it| it.temporary).collect();
    assert_eq!(temporary, [false, true]);
    assert!(projects.suggestions().is_empty());
}

#[test]
fn usage_from_folders_nobody_looked_at_is_folded_too() {
    let looks = [see(1, "/w/app")
        .repo("https://github.com/Acme/App.git", &["c1"])
        .look()];
    let mut held = projects_of(&WriterId::new("w1"), "/w/app/.worktrees/x", &[]);
    let (_, held) = held.remove(0);
    let projects = Projects::new(&looks.each_ref(), std::slice::from_ref(&held), &[]);
    assert_eq!(projects.shown_as(&held).as_str(), A);
    assert_eq!(projects.all()[&id(A)].place, "github.com/Acme/App");
    let never = id("folder:w9:/x");
    assert_eq!(projects.shown_as(&never), &never);
}

const ADDRESSES: [&str; 6] = ["", ACME, ACME_NEW, ACME_NEWER, GLOBEX, "/w/a"];
const FOLDERS: [&str; 4] = ["/w/a", "/w/b", "/w/a/sub", "/w/a/.worktrees/x"];

fn any_look() -> impl Strategy<Value = See> {
    let commits = prop::sample::subsequence(vec!["c1", "c2", "c3"], 0..=2);
    let remotes = (0..ADDRESSES.len(), 0..ADDRESSES.len(), commits);
    let made = prop::option::of(0i64..3);
    (
        0i64..6,
        any::<bool>(),
        0..FOLDERS.len(),
        0u8..5,
        remotes,
        made,
    )
        .prop_map(
            |(at, second, folder, kind, (origin, other, commits), made)| {
                let mut look = see(at, FOLDERS[folder]);
                look.made = made;
                if second {
                    look = look.on("w2");
                }
                match kind {
                    0 => look,
                    1 => look.gone(),
                    _ => {
                        let main = if folder == 1 { "/w/b" } else { "/w/a" };
                        let look = look.of(main, ADDRESSES[origin], &commits);
                        match ADDRESSES[other] {
                            "" => look,
                            address => look.also("upstream", address),
                        }
                    }
                }
            },
        )
}

fn any_choice() -> impl Strategy<Value = ProjectChoice> {
    let names = [A, A2, A3, G, "folder:w1:/w/a", "folder:w1:/w/b"];
    (0..names.len(), 1..names.len(), any::<bool>(), 0i64..6).prop_map(move |(a, step, one, at)| {
        choice(names[a], names[(a + step) % names.len()], one, at)
    })
}

proptest! {
    #[test]
    fn no_order_and_no_repetition_changes_the_answer(
        sees in prop::collection::vec(any_look(), 0..14),
        choices in prop::collection::vec(any_choice(), 0..5),
        seed in any::<u64>(),
    ) {
        let shuffled = |length: usize| {
            let mut order: Vec<_> = (0..length).chain((0..length).take(3)).collect();
            order.sort_by_key(|it| (*it as u64 + 1).wrapping_mul(seed | 1).rotate_left(17));
            order
        };
        let looks: Vec<_> = sees.iter().map(See::look).collect();
        let held = [id("folder:w1:/w/a"), id("folder:w3:/x")];
        let first = Projects::new(&looks.iter().collect::<Vec<_>>(), &held, &choices);
        let other_looks: Vec<_> = shuffled(looks.len()).into_iter().map(|it| &looks[it]).collect();
        let other_choices: Vec<_> =
            shuffled(choices.len()).into_iter().map(|it| choices[it].clone()).collect();
        let again = Projects::new(&other_looks, &held, &other_choices);
        prop_assert_eq!(&first, &again);

        let w1 = WriterId::new("w1");
        let of = |looks: &[&FolderObservation]| projects_of(&w1, "/w/a", looks);
        let projects = of(&looks.iter().collect::<Vec<_>>());
        prop_assert_eq!(&projects, &of(&other_looks));
        prop_assert_eq!(projects[0].0, UtcMs(i64::MIN));
        prop_assert!(projects.windows(2).all(|two| two[0].0 < two[1].0 && two[0].1 != two[1].1));
    }

    /// Whatever Pacer sees later, and whatever else was said before.
    #[test]
    fn the_last_word_on_a_pair_always_holds(
        sees in prop::collection::vec(any_look(), 0..14),
        choices in prop::collection::vec(any_choice(), 0..5),
        mut last in any_choice(),
    ) {
        last.at = UtcMs(100);
        let looks: Vec<_> = sees.iter().map(See::look).collect();
        let mut choices = choices;
        choices.push(last.clone());
        let projects = Projects::new(&looks.iter().collect::<Vec<_>>(), &[], &choices);
        let one = projects.shown_as(&last.pair.project) == projects.shown_as(&last.pair.other);
        prop_assert_eq!(one, last.pair.one);
    }

    #[test]
    fn every_name_is_in_one_project_and_suggestions_are_between_two(
        sees in prop::collection::vec(any_look(), 0..14),
        choices in prop::collection::vec(any_choice(), 0..5),
    ) {
        let looks: Vec<_> = sees.iter().map(See::look).collect();
        let projects = Projects::new(&looks.iter().collect::<Vec<_>>(), &[], &choices);
        for look in &looks {
            let (_, name) = projects_of(&look.writer, &look.folder, &[look]).remove(0);
            let shown = projects.shown_as(&name);
            prop_assert!(projects.all()[shown].names.contains(&name));
            prop_assert_eq!(projects.shown_as(shown), shown);
        }
        for suggestion in projects.suggestions() {
            for side in [&suggestion.project, &suggestion.other] {
                prop_assert_eq!(projects.shown_as(side), side);
            }
            prop_assert_ne!(&suggestion.project, &suggestion.other);
        }
        let names = projects.display_names(|_| None, str::to_owned);
        let different: BTreeSet<_> = names.values().map(|it| it.to_lowercase()).collect();
        prop_assert_eq!(different.len(), projects.all().len());
    }
}
