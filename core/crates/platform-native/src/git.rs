//! What git says about a folder, read from git's own files. Git itself is run
//! only for the first commits, which take its knowledge of packed objects.
//!
//! Reading is faster than git (a whole history is looked at in seconds), works
//! where git refuses a repository that belongs to another user, and cannot be
//! misled by a `GIT_DIR` in the environment.

mod config;
mod first_commits;
mod paths;
mod ssh;

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use pacer_domain::{
    Extras, FolderObservation, FolderState, ProviderId, Remote, RemoteAddress, Repository, UtcMs,
    WriterId,
};
use pacer_ports::Folders;

use config::Config;
use first_commits::FirstCommits;

/// For one look, git's own time included. A healthy disk answers in
/// milliseconds; a network disk whose server is gone may never answer.
const LIMIT: Duration = Duration::from_secs(3);

/// [`Folders`] on this machine.
pub struct GitFolders {
    machine: Arc<Machine>,
    /// Folders whose look has not come back.
    stuck: Arc<Mutex<Vec<String>>>,
}

/// What is the same for every look.
struct Machine {
    home: Option<PathBuf>,
    first_commits: FirstCommits,
}

/// What one look found.
struct Found {
    state: FolderState,
    temporary: bool,
    repository: Option<Repository>,
}

impl Default for GitFolders {
    fn default() -> Self {
        Self::with_home(std::env::home_dir())
    }
}

impl GitFolders {
    /// `home` is whose settings of git and ssh are read.
    pub fn with_home(home: Option<PathBuf>) -> Self {
        let machine = Machine {
            home: home.map(|home| fs::canonicalize(&home).unwrap_or(home)),
            first_commits: FirstCommits::default(),
        };
        Self {
            machine: Arc::new(machine),
            stuck: Arc::default(),
        }
    }

    /// Looks on a thread of its own, because a read from a dead network disk
    /// cannot be called off. That thread is left behind, and no second one is
    /// sent after it to the same place.
    fn find(&self, folder: &str) -> Option<Found> {
        let beside = |other: &String| {
            let around = Path::new(other).parent();
            around.is_some_and(|around| Path::new(folder).starts_with(around))
        };
        if lock(&self.stuck).iter().any(beside) {
            return None;
        }
        let (send, receive) = mpsc::channel();
        let (machine, stuck) = (Arc::clone(&self.machine), Arc::clone(&self.stuck));
        let name = folder.to_owned();
        let look = move || {
            // Nobody may be waiting any more.
            let _ = send.send(machine.look(&name));
            let mut stuck = lock(&stuck);
            if let Some(at) = stuck.iter().position(|other| *other == name) {
                stuck.swap_remove(at);
            }
        };
        thread::Builder::new().spawn(look).ok()?;
        match receive.recv_timeout(LIMIT) {
            Ok(found) => found,
            Err(_) => {
                let mut stuck = lock(&self.stuck);
                // It may have come back just now; with the lock held it cannot
                // leave the list before it is on it.
                match receive.try_recv() {
                    Ok(found) => found,
                    Err(TryRecvError::Empty) => {
                        stuck.push(folder.to_owned());
                        None
                    }
                    Err(TryRecvError::Disconnected) => None,
                }
            }
        }
    }
}

/// The branch that is checked out around `folder` at this moment, or `HEAD` when it is none:
/// what `git rev-parse --abbrev-ref HEAD` says there.
pub fn branch(folder: &Path) -> Option<String> {
    let mut around = folder.ancestors();
    let checkout = around.find_map(|top| Checkout::at(top).ok().flatten())?;
    let head = paths::read_line(&checkout.git_dir.join("HEAD")).ok()?;
    let branch = head.strip_prefix("ref: refs/heads/");
    Some(branch.unwrap_or("HEAD").to_owned())
}

/// Nothing is done under the lock that could leave the list half changed.
fn lock(stuck: &Mutex<Vec<String>>) -> MutexGuard<'_, Vec<String>> {
    stuck.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Folders for GitFolders {
    fn look(
        &self,
        provider: &ProviderId,
        writer: &WriterId,
        at: UtcMs,
        folder: &str,
    ) -> Option<FolderObservation> {
        let found = self.find(folder)?;
        Some(FolderObservation {
            provider: provider.clone(),
            writer: writer.clone(),
            at,
            folder: folder.to_owned(),
            state: found.state,
            temporary: found.temporary,
            repository: found.repository,
            extras: Extras::default(),
        })
    }
}

impl Machine {
    /// `None`: it could not be looked at.
    fn look(&self, folder: &str) -> Option<Found> {
        let path = paths::native(folder)?;
        let temporary = paths::is_temporary(&path);
        // The path git would show, with no symbolic link in it.
        let (state, start) = match fs::canonicalize(&path) {
            Ok(real) if real.is_dir() => (FolderState::Plain, real),
            Ok(_) => (FolderState::Gone, path),
            Err(error) if is_missing(&error) => {
                if paths::is_on_missing_disk(&path) {
                    return None;
                }
                (FolderState::Gone, paths::where_it_was(&path))
            }
            Err(_) => return None,
        };
        let repository = self.repository_around(&start).ok()?;
        Some(Found {
            state: match (&repository, state) {
                (Some(_), FolderState::Plain) => FolderState::Repository,
                (_, state) => state,
            },
            temporary,
            repository,
        })
    }

    /// The repository a folder is in. For a folder that is gone, the one that
    /// still stands around where it was.
    fn repository_around(&self, folder: &Path) -> io::Result<Option<Repository>> {
        for top in folder.ancestors() {
            // A repository of a whole home folder holds its settings files. The
            // work in the folders below it is not part of it.
            if top != folder && self.home.as_deref() == Some(top) {
                return Ok(None);
            }
            if let Some(found) = Checkout::at(top)? {
                return Ok(Some(self.describe(&found, folder)));
            }
        }
        Ok(None)
    }

    fn describe(&self, checkout: &Checkout, folder: &Path) -> Repository {
        let subpath = folder.strip_prefix(&checkout.top).unwrap_or(Path::new(""));
        let mut repository = Repository {
            main: paths::text(&checkout.main()),
            top: paths::text(&checkout.top),
            subpath: paths::text(subpath),
            parent: checkout.parent().map(|parent| paths::text(&parent)),
            made: checkout.made(),
            ..Repository::default()
        };
        if let Some(config) = &checkout.config {
            repository.remotes = self.remotes(config);
        }
        if checkout.has_whole_history() {
            let commits = self.first_commits.of(&checkout.top, &checkout.git_dir);
            repository.first_commits = commits;
        }
        repository
    }

    fn remotes(&self, config: &Config) -> Vec<Remote> {
        let mut remotes: Vec<Remote> = Vec::new();
        for (name, url) in config.remotes() {
            if remotes.iter().all(|known| known.name != name) {
                remotes.push(Remote {
                    name: name.to_owned(),
                    address: self.address(config, url),
                    extras: Extras::default(),
                });
            }
        }
        remotes
    }

    /// Where a remote really is, when its host is a name that only this
    /// machine's settings explain.
    fn address(&self, config: &Config, url: &str) -> RemoteAddress {
        let url = match &self.home {
            Some(home) if config::is_shorthand(url) => config.written_out(url, home),
            _ => url.to_owned(),
        };
        let address = RemoteAddress::parse(&url);
        if let (Some(home), true) = (&self.home, ssh::is_ssh(&url))
            && let Some((host, path)) = address.as_str().split_once('/')
            && let Some(real) = ssh::host_name(host, home)
        {
            return RemoteAddress::parse(&format!("{real}/{path}"));
        }
        address
    }
}

/// A folder git works in, and where it keeps the repository.
struct Checkout {
    top: PathBuf,
    /// What git keeps for this checkout alone.
    git_dir: PathBuf,
    /// What git calls the common directory: shared by every worktree.
    common: PathBuf,
    /// Made by `git worktree add`.
    is_worktree: bool,
    /// `None` when the repository itself is gone, which a worktree can outlive.
    config: Option<Config>,
}

impl Checkout {
    /// The checkout whose top is exactly `folder`. Also a folder that is itself
    /// a repository with no checkout, as on a server.
    fn at(folder: &Path) -> io::Result<Option<Self>> {
        let dot_git = folder.join(".git");
        let git_dir = match fs::metadata(&dot_git) {
            Ok(found) if found.is_dir() => dot_git,
            Ok(_) => match paths::read_pointer(&dot_git)? {
                Some(target) if is_git_dir(&target)? => target,
                // The folder still says whose worktree it was.
                Some(target) => return Ok(Self::of_gone(folder, &target)),
                None => return Ok(None),
            },
            Err(error) if is_missing(&error) => folder.to_owned(),
            Err(error) => return Err(error),
        };
        if !is_git_dir(&git_dir)? {
            return Ok(None);
        }
        let git_dir = fs::canonicalize(git_dir)?;
        let common = match paths::read_line(&git_dir.join("commondir")) {
            Ok(common) => fs::canonicalize(git_dir.join(paths::from_git(&common)))?,
            Err(error) if is_missing(&error) => git_dir.clone(),
            Err(error) => return Err(error),
        };
        let config = match paths::read_text(&common.join("config")) {
            Ok(text) => Config::parse(&text),
            Err(error) if is_missing(&error) => Config::default(),
            Err(error) => return Err(error),
        };
        Ok(Some(Self {
            top: folder.to_owned(),
            is_worktree: common != git_dir,
            git_dir,
            common,
            config: Some(config),
        }))
    }

    /// A worktree whose repository was deleted or moved away.
    fn of_gone(top: &Path, git_dir: &Path) -> Option<Self> {
        let worktrees = git_dir.parent()?;
        (worktrees.file_name()? == "worktrees").then(|| {
            Some(Self {
                top: top.to_owned(),
                git_dir: git_dir.to_owned(),
                common: worktrees.parent()?.to_owned(),
                is_worktree: true,
                config: None,
            })
        })?
    }

    /// The main checkout: the folder a repository is known by, whichever of its
    /// worktrees one is in.
    fn main(&self) -> PathBuf {
        let named = |name: &str| self.common.file_name().is_some_and(|it| it == name);
        if !self.is_worktree && !named(".git") {
            return self.top.clone(); // a submodule, or a repository with no checkout
        }
        let worktree = self.config.as_ref().and_then(Config::worktree);
        if let (Some(worktree), false) = (worktree, named(".git")) {
            let main = self.common.join(paths::from_git(worktree));
            return fs::canonicalize(&main).unwrap_or(main);
        }
        // `app/.git`, and the habit of keeping a repository that has only
        // worktrees in `app/.bare`. Any other name is the repository's own.
        let hidden = self.common.file_name().is_some_and(|name| {
            let name = name.to_string_lossy();
            name.starts_with('.')
        });
        match self.common.parent() {
            Some(around) if hidden => around.to_owned(),
            _ => self.common.clone(),
        }
    }

    /// The outermost repository this one is a submodule of, known by where git
    /// keeps a submodule: inside the repository around it.
    fn parent(&self) -> Option<PathBuf> {
        let common = self.common.to_str()?;
        let (around, inside) = common.split_once("/.git/")?;
        let mut inside = inside.split('/');
        inside.any(|part| part == "modules").then(|| around.into())
    }

    /// When `git init` or `git clone` made the repository here: git then writes
    /// `description`, from a template, and never again. The time a folder was made would
    /// say it too, but is not kept when a checkout is copied or restored with its times,
    /// and many file systems have none. In whole seconds, as an archive keeps it.
    fn made(&self) -> Option<UtcMs> {
        let description = fs::metadata(self.common.join("description")).ok()?;
        let since = description
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?;
        let seconds = i64::try_from(since.as_secs()).ok()?;
        (seconds > 0).then(|| UtcMs(seconds.saturating_mul(1000)))
    }

    /// A shallow clone's oldest commit is only where the copy was cut off.
    fn has_whole_history(&self) -> bool {
        self.config.is_some() && !self.common.join("shallow").exists()
    }
}

/// As git tells one: an empty `.git` is none, and git looks further up.
fn is_git_dir(folder: &Path) -> io::Result<bool> {
    // A worktree's own has no `objects`, but says where they are.
    for parts in [&["HEAD", "objects", "refs"][..], &["HEAD", "commondir"]] {
        let mut all = true;
        for part in parts {
            match fs::symlink_metadata(folder.join(part)) {
                Ok(_) => {}
                Err(error) if is_missing(&error) => all = false,
                Err(error) => return Err(error),
            }
        }
        if all {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}
