//! Looks at folders that git itself made.

#![cfg(unix)]
#![allow(clippy::disallowed_methods)] // the tests run git to make repositories
#![allow(clippy::unwrap_used)] // in what the tests share, too

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use pacer_domain::{FolderObservation, FolderState, ProviderId, Repository, UtcMs, WriterId};
use pacer_platform_native::git::{GitFolders, branch};
use pacer_ports::Folders;

const URL: &str = "https://user:hunter2@git.example/acme/app.git";

/// A folder of its own for each test, with a home folder in it.
struct Scratch {
    root: PathBuf,
    folders: GitFolders,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("pacer-git-{}-{number}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("home")).unwrap();
        let root = root.canonicalize().unwrap();
        let folders = GitFolders::with_home(Some(root.join("home")));
        Self { root, folders }
    }

    fn path(&self, name: &str) -> String {
        match name {
            "" => self.root.display().to_string(),
            name => self.root.join(name).display().to_string(),
        }
    }

    fn folder(&self, name: &str) -> &Self {
        fs::create_dir_all(self.root.join(name)).unwrap();
        self
    }

    fn file(&self, name: &str, text: &str) -> &Self {
        fs::write(self.root.join(name), text).unwrap();
        self
    }

    fn git(&self, folder: &str, args: &str) -> &Self {
        let output = Command::new("git")
            .args(["-c", "user.name=A", "-c", "user.email=a@acme.example"])
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args.split(' '))
            .current_dir(self.root.join(folder))
            .env("HOME", self.root.join("home"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {args}: {said}");
        self
    }

    /// A repository with an address and one commit.
    fn repository(&self, name: &str) -> &Self {
        self.folder(name)
            .git(name, "init -q")
            .git(name, &format!("remote add origin {URL}"))
            .commit(name)
    }

    fn commit(&self, name: &str) -> &Self {
        self.git(name, &format!("commit -q --allow-empty -m {name}"))
    }

    fn try_look(&self, folder: &str) -> Option<FolderObservation> {
        let (provider, writer) = (ProviderId::new("agent"), WriterId::new("w1"));
        self.folders.look(&provider, &writer, UtcMs(1), folder)
    }

    fn look(&self, name: &str) -> FolderObservation {
        self.try_look(&self.path(name)).unwrap()
    }

    fn found(&self, name: &str) -> Repository {
        let look = self.look(name);
        assert_eq!(look.state, FolderState::Repository, "{name}");
        look.repository.unwrap()
    }

    /// What was found, short: main checkout, top, folder below it, addresses,
    /// how many first commits.
    fn short(&self, found: &Repository) -> (String, String, String, Vec<String>, usize) {
        let inside = |path: &str| {
            let root = self.path("");
            path.strip_prefix(&format!("{root}/"))
                .unwrap_or(path)
                .to_owned()
        };
        let addresses = found.remotes.iter().map(|it| {
            let address = it.address.as_str();
            format!(
                "{} {}",
                it.name,
                address.strip_suffix(".git").unwrap_or(address)
            )
        });
        (
            inside(&found.main),
            inside(&found.top),
            found.subpath.clone(),
            addresses.collect(),
            found.first_commits.len(),
        )
    }

    fn check(&self, name: &str, expected: (&str, &str, &str, &[&str], usize)) {
        let (main, top, subpath, addresses, commits) = expected;
        let addresses = addresses.iter().map(|it| (*it).to_owned()).collect();
        assert_eq!(
            self.short(&self.found(name)),
            (main.into(), top.into(), subpath.into(), addresses, commits),
            "{name}"
        );
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const ORIGIN: &[&str] = &["origin git.example/acme/app"];

#[test]
fn a_checkout_its_folders_and_its_worktrees() {
    let here = Scratch::new();
    here.repository("app")
        .folder("app/packages/api")
        .git("app", "worktree add -q ../app-fix")
        .git("app", "worktree add -q .worktrees/x")
        .git("app", "remote add upstream git@git.example:globex/app.git")
        .folder("app-fix/packages/api");
    let both: &[&str] = &[
        "origin git.example/acme/app",
        "upstream git.example/globex/app",
    ];
    here.check("app", ("app", "app", "", both, 1));
    here.check("app/packages/api", ("app", "app", "packages/api", both, 1));
    here.check("app-fix", ("app", "app-fix", "", both, 1));
    here.check(
        "app-fix/packages/api",
        ("app", "app-fix", "packages/api", both, 1),
    );
    here.check("app/.worktrees/x", ("app", "app/.worktrees/x", "", both, 1));
    here.check("app/.git/refs", ("app", "app/.git", "refs", both, 1));
    assert_eq!(
        here.found("app").first_commits,
        here.found("app-fix").first_commits
    );
}

/// What tells a repository from another one in the same place, whatever either of them
/// is called. Checked on Linux (ext4, and overlayfs in a container) and macOS.
#[test]
fn a_rename_keeps_when_a_repository_was_made_and_a_new_clone_does_not() {
    let here = Scratch::new();
    here.repository("lib").repository("app");
    let add = format!("submodule add -q {} vendor/lib", here.path("lib"));
    here.git("app", &add)
        .git("app", "commit -q -m lib")
        .git("app", "worktree add -q ../app-fix");
    // Made some time ago, as `git init` left them.
    let ago = std::time::SystemTime::now() - Duration::from_secs(100_000);
    let made_then = |description: &str| {
        let mut file = fs::File::options();
        let file = file.append(true).open(here.root.join(description));
        file.unwrap().set_modified(ago).unwrap();
    };
    made_then("app/.git/description");
    made_then("app/.git/modules/vendor/lib/description");
    let made = |name: &str| here.found(name).made.unwrap();
    let (app, lib) = (made("app"), made("app/vendor/lib"));
    assert_eq!(made("app-fix"), app);
    assert_eq!(app.0 % 1000, 0);

    // All that git does in a repository's life, or most of it.
    here.git(
        "app",
        "remote set-url origin git@git.example:globex/web.git",
    )
    .git("app", "config user.name Somebody")
    .git("app", "checkout -q -b other")
    .commit("app")
    .git("app", "checkout -q main")
    .git("app", "merge -q other")
    .git("app", "branch -D other")
    .git("app", "gc -q")
    .git("app", "init -q")
    .git("app", "submodule update -q --init --force")
    .git("app/vendor/lib", "checkout -q -b fix")
    .git("app/vendor/lib", "remote rename origin upstream")
    .git("app", "fetch -q vendor/lib");
    assert_eq!((made("app"), made("app/vendor/lib")), (app, lib));
    fs::rename(here.root.join("app"), here.root.join("moved")).unwrap();
    assert_eq!(made("moved"), app);

    here.git("", "clone -q moved app");
    assert!(made("app") > app);
    // Without it the first commits are still there to tell by.
    fs::remove_file(here.root.join("app/.git/description")).unwrap();
    assert_eq!(here.found("app").made, None);
    assert_eq!(here.found("app").first_commits.len(), 1);
}

#[test]
fn no_look_holds_a_password() {
    let here = Scratch::new();
    let look = format!("{:?}", here.repository("app").look("app"));
    assert!(look.contains("git.example/acme/app") && !look.contains("hunter2"));
}

#[test]
fn folders_with_no_repository_and_folders_that_are_gone() {
    let here = Scratch::new();
    here.repository("w/app")
        .repository("w/lib")
        .folder("w/notes");
    here.file("w/notes/file", "");
    for (name, state) in [
        ("w", FolderState::Plain),
        ("w/notes", FolderState::Plain),
        ("w/old", FolderState::Gone),
        ("w/notes/file", FolderState::Gone),
    ] {
        let look = here.look(name);
        assert_eq!((look.state, look.repository), (state, None), "{name}");
        assert_eq!(look.folder, here.path(name));
        assert!(look.temporary, "{name}");
    }
    // Gone, with a checkout still standing around it.
    let look = here.look("w/app/.worktrees/fix/api");
    assert_eq!(look.state, FolderState::Gone);
    let found = here.short(&look.repository.unwrap());
    let below = ".worktrees/fix/api".to_owned();
    assert_eq!((found.0, found.2, found.4), ("w/app".into(), below, 1));
}

#[test]
fn a_repository_of_the_home_folder_is_not_around_everything_in_it() {
    let here = Scratch::new();
    here.repository("home")
        .folder("home/notes")
        .repository("home/app");
    here.check("home", ("home", "home", "", ORIGIN, 1));
    here.check("home/app", ("home/app", "home/app", "", ORIGIN, 1));
    assert_eq!(here.look("home/notes").state, FolderState::Plain);
    assert_eq!(here.look("home/old").repository, None);
}

#[test]
fn repositories_without_a_checkout() {
    let here = Scratch::new();
    here.repository("app")
        .git("", "clone -q --bare app server.git");
    let origin = format!("origin {}", here.path("app"));
    let origin: &[&str] = &[&origin];
    here.git("server.git", "worktree add -q ../fix");
    here.check("server.git", ("server.git", "server.git", "", origin, 1));
    here.check(
        "server.git/refs",
        ("server.git", "server.git", "refs", origin, 1),
    );
    here.check("fix", ("server.git", "fix", "", origin, 1));

    // The habit of hiding it in the folder that holds its worktrees.
    here.folder("lib")
        .git("", "clone -q --bare app lib/.bare")
        .file("lib/.git", "gitdir: ./.bare\n")
        .git("lib", "worktree add -q main");
    here.check("lib", ("lib", "lib", "", origin, 1));
    here.check("lib/main", ("lib", "lib/main", "", origin, 1));
}

#[test]
fn a_submodule_is_its_own_repository() {
    let here = Scratch::new();
    here.repository("lib").repository("app");
    let add = format!("submodule add -q {} vendor/lib", here.path("lib"));
    here.git("app", &add).git("app", "commit -q -m lib");
    let origin = format!("origin {}", here.path("lib"));
    here.check(
        "app/vendor/lib",
        ("app/vendor/lib", "app/vendor/lib", "", &[&origin], 1),
    );
    let parent = |name| here.found(name).parent;
    assert_eq!(parent("app/vendor/lib"), Some(here.path("app")));
    assert_eq!(parent("app"), None);
    // A worktree of the submodule, and one of the repository around it.
    here.git("app/vendor/lib", "worktree add -q ../../../lib-fix")
        .git("app", "worktree add -q ../app-fix")
        .git("app-fix", "submodule update -q --init");
    here.check("lib-fix", ("app/vendor/lib", "lib-fix", "", &[&origin], 1));
    assert_eq!(parent("lib-fix"), Some(here.path("app")));
    assert_eq!(parent("app-fix/vendor/lib"), Some(here.path("app")));
}

#[test]
fn a_worktree_outlives_its_main_checkout() {
    let here = Scratch::new();
    here.repository("app").git("app", "worktree add -q ../fix");
    fs::remove_dir_all(here.root.join("app")).unwrap();
    here.check("fix", ("app", "fix", "", &[], 0));
}

#[test]
fn histories_that_cannot_be_read() {
    let mut here = Scratch::new();
    here.folder("new").git("new", "init -q");
    here.check("new", ("new", "new", "", &[], 0));

    here.repository("app").commit("app");
    let clone = format!("clone -q --depth 1 file://{} shallow", here.path("app"));
    here.git("", &clone);
    assert!(here.found("shallow").first_commits.is_empty());
    here.git("shallow", "fetch -q --unshallow");
    assert_eq!(
        here.found("shallow").first_commits,
        here.found("app").first_commits
    );

    // Two histories put together have two beginnings.
    here.repository("lib").git("app", "fetch -q ../lib").git(
        "app",
        "merge -q --allow-unrelated-histories -m both FETCH_HEAD",
    );
    // Another pass: one does not ask git the same thing twice.
    here.folders = GitFolders::with_home(None);
    assert_eq!(here.found("app").first_commits.len(), 2);
}

#[test]
fn odd_places() {
    let here = Scratch::new();
    here.repository("app")
        .folder("app/api")
        .folder("app/empty/.git");
    symlink(here.root.join("app"), here.root.join("link")).unwrap();
    here.check("link/api", ("app", "app", "api", ORIGIN, 1));
    let gone = here.look("link/old").repository.unwrap();
    assert_eq!(gone.top, here.path("app"));
    // An empty `.git` is no repository, so the one around it counts.
    here.check("app/empty", ("app", "app", "empty", ORIGIN, 1));
    // A `.git` file that says nothing.
    here.folder("app/odd").file("app/odd/.git", "nothing");
    here.check("app/odd", ("app", "app", "odd", ORIGIN, 1));

    for nowhere in ["", "app", "~/app", "\0"] {
        assert_eq!(here.try_look(nowhere), None, "{nowhere:?}");
    }
    assert_eq!(here.try_look("/Volumes/No such disk 7/app"), None);
}

#[test]
fn a_folder_this_user_may_not_read_is_not_gone() {
    let here = Scratch::new();
    here.repository("app").folder("shut/app");
    let shut = |name: &str, mode| {
        fs::set_permissions(here.root.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    shut("shut", 0o000);
    shut("app/.git", 0o000);
    let readable = fs::read_dir(here.root.join("shut")).is_ok(); // as root
    let looks = [
        here.try_look(&here.path("shut/app")),
        here.try_look(&here.path("app")),
    ];
    shut("shut", 0o755);
    shut("app/.git", 0o755);
    if !readable {
        assert_eq!(looks, [None, None]);
    }
}

/// A pipe nobody writes to holds up a read as a dead network disk does.
#[test]
fn a_disk_that_does_not_answer_holds_up_one_look_only() {
    let here = Scratch::new();
    here.repository("app").folder("disk/app/.git/objects");
    here.folder("disk/app/.git/refs")
        .file("disk/app/.git/HEAD", "");
    let config = here.root.join("disk/app/.git/config");
    let made = Command::new("mkfifo").arg(&config).status().unwrap();
    assert!(made.success());

    let started = Instant::now();
    assert_eq!(here.try_look(&here.path("disk/app")), None);
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(10), "{waited:?}");
    // Not asked again, nor anything beside it; the rest of the disk is fine.
    let started = Instant::now();
    assert_eq!(here.try_look(&here.path("disk/app")), None);
    assert_eq!(here.try_look(&here.path("disk/lib")), None);
    assert!(started.elapsed() < waited / 2);
    here.check("app", ("app", "app", "", ORIGIN, 1));

    // It answers after all.
    fs::write(&config, "").unwrap();
    let back = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        here.try_look(&here.path("disk/lib")).is_some()
    });
    assert!(back);
}

#[test]
fn names_that_only_this_machine_knows() {
    let here = Scratch::new();
    here.folder("home/.ssh/more")
        .file(
            "home/.ssh/config",
            "# two logins\nHost git.example-work other\n  HostName git.example\n\
             Match exec \"touch /nowhere\"\n  HostName wrong.example\n\
             Host *\nInclude more/*.conf\n",
        )
        .file("home/.ssh/more/a.conf", "Host b?x\nHostName=%h.example\n")
        .file(
            "home/.gitconfig",
            "[url \"git@git.example-work:\"]\n\tinsteadOf = \"ex:\"\n\
             [url \"https://mirror.example/\"]\n\tinsteadOf = https://\n",
        );
    for (url, address) in [
        ("git@git.example-work:acme/app.git", "git.example/acme/app"),
        ("ssh://git@other/acme/app.git", "git.example/acme/app"),
        ("ex:acme/app", "git.example/acme/app"),
        ("git@box:/srv/app.git", "box.example/srv/app"),
        ("git@elsewhere:acme/app.git", "elsewhere/acme/app"),
        ("https://other/acme/app.git", "other/acme/app"),
        ("https://git.example/acme/app.git", "git.example/acme/app"),
    ] {
        let here = here.folder("app").git("app", "init -q");
        let config = format!("[remote \"origin\"]\n\turl = {url}\n");
        fs::write(here.root.join("app/.git/config"), config).unwrap();
        let expected = format!("origin {address}");
        here.check("app", ("app", "app", "", &[&expected], 0));
    }
}

/// One test changes the environment, in a process of its own: a child of this
/// one, started as git hooks and some tools start programs.
#[test]
fn the_environment_cannot_point_at_another_repository() {
    const IN_CHILD: &str = "PACER_TEST_LOOK";
    if let Ok(folder) = std::env::var(IN_CHILD) {
        let folders = GitFolders::with_home(None);
        let look = folders.look(
            &ProviderId::new("agent"),
            &WriterId::new("w1"),
            UtcMs(1),
            &folder,
        );
        let commits = look.unwrap().repository.unwrap().first_commits;
        fs::write(Path::new(&folder).join("commits"), commits.join(" ")).unwrap();
        return;
    }
    let here = Scratch::new();
    here.repository("app").repository("other");
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "the_environment_cannot_point_at_another_repository",
        ])
        .env(IN_CHILD, here.path("app"))
        .env("GIT_DIR", here.path("other/.git"))
        .env("GIT_WORK_TREE", here.path("other"))
        .output()
        .unwrap();
    assert!(status.status.success());
    let seen = fs::read_to_string(here.root.join("app/commits")).unwrap();
    assert_eq!(seen, here.found("app").first_commits.join(" "));
    assert_ne!(seen, here.found("other").first_commits.join(" "));
}

#[test]
fn the_branch_is_that_of_the_worktree_one_is_in() {
    let place = Scratch::new();
    place.folder("app/src").git("app", "init");
    let of = |name: &str| branch(Path::new(&place.path(name)));
    // Before the first commit too.
    assert_eq!(of("app/src").as_deref(), Some("main"));
    place.git("app", "commit --allow-empty -m first");
    place.git("app", "worktree add -b fix/limits ../beside");
    assert_eq!(of("beside").as_deref(), Some("fix/limits"));
    assert_eq!(of("app").as_deref(), Some("main"));
    place.git("beside", "checkout --detach");
    assert_eq!(of("beside").as_deref(), Some("HEAD"));
    assert_eq!(of("home"), None);
    assert_eq!(of("nowhere"), None);
}
