//! The commits a repository began with. Two clones of one repository share them
//! whatever they are called, and no two repositories share one by accident.

use std::collections::HashMap;
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use super::paths;

/// Git walks the whole history for this: 10 ms for this repository's 600 commits,
/// 0.8 s for a made-up one of 300,000 (0.1 s once git has written its commit
/// graph). Beyond the limit the commits stay unknown, which only means that a
/// rename of such a repository is asked about instead of recognised.
const LIMIT: Duration = Duration::from_secs(2);

/// How long an answer stands. Long enough for one pass over everything: a year of
/// use leaves thousands of folders that lay in the same few checkouts. Not longer,
/// because merging another history changes the answer.
const KNOWN_FOR: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct FirstCommits {
    git: OnceLock<Option<PathBuf>>,
    known: Mutex<HashMap<Asked, (Instant, Vec<String>)>>,
}

/// A checkout, the branch it is on, and when its repository was made: another
/// one in the same place is a new question.
type Asked = (PathBuf, String, Option<SystemTime>);

impl FirstCommits {
    /// All commits without a parent that the checkout at `top` descends from,
    /// sorted. Empty when git cannot say.
    #[allow(clippy::disallowed_methods)] // how long ago, not what time it is
    pub fn of(&self, top: &Path, git_dir: &Path) -> Vec<String> {
        let made = git_dir.metadata().and_then(|found| found.created()).ok();
        let branch = paths::read_line(&git_dir.join("HEAD")).unwrap_or_default();
        let asked = (git_dir.to_owned(), branch, made);
        if let Some((at, commits)) = self.known().get(&asked)
            && at.elapsed() < KNOWN_FOR
        {
            return commits.clone();
        }
        let Some(git) = self.git.get_or_init(find_git) else {
            return Vec::new();
        };
        let commits = read(git, top);
        // No answer too: a history too long to walk is not walked for each folder.
        let answer = (Instant::now(), commits.clone());
        self.known().insert(asked, answer);
        commits
    }

    fn known(&self) -> MutexGuard<'_, HashMap<Asked, (Instant, Vec<String>)>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn read(git: &Path, top: &Path) -> Vec<String> {
    let output = run(git, top).unwrap_or_default();
    let is_hash = |line: &&str| line.len() >= 40 && line.bytes().all(|b| b.is_ascii_hexdigit());
    let mut commits: Vec<_> = output.lines().filter(is_hash).map(str::to_owned).collect();
    commits.sort();
    commits
}

#[allow(clippy::disallowed_methods)] // this crate is where processes start
fn run(git: &Path, top: &Path) -> Option<String> {
    let mut command = Command::new(git);
    // Nothing from the environment may point git at another repository.
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let mut child = command
        .arg("-C")
        .arg(top)
        .args(["rev-list", "--max-parents=0", "HEAD", "--"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        // A clone that left objects out must not fetch them now.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        // A replacement can give a commit other parents on this machine only.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if started.elapsed() < LIMIT => thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    Some(output)
}

/// The git to run. On a Mac without Apple's developer tools `/usr/bin/git` is
/// only a program that opens a window offering to install them, so there the real
/// one is looked for.
fn find_git() -> Option<PathBuf> {
    let stand_in = Path::new("/usr/bin/git");
    let path = env::var_os("PATH").unwrap_or_default();
    let on_path = env::split_paths(&path).map(|folder| folder.join("git"));
    let usual = [
        "/opt/homebrew/bin/git",
        "/usr/local/bin/git",
        "/var/db/xcode_select_link/usr/bin/git",
        "/Library/Developer/CommandLineTools/usr/bin/git",
    ];
    on_path
        .chain(usual.map(PathBuf::from))
        .filter(|git| !cfg!(target_os = "macos") || git != stand_in)
        .find(|git| git.is_absolute() && git.is_file())
}
