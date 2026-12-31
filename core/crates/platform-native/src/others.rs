//! Other programs on this computer, asked a short question: what a tool that the person
//! installed knows and Pacer cannot read itself.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use pacer_ports::{PlatformError, Programs};

/// Where the system's own programs are, which a program that is asked may run in turn: on a
/// Mac `security`, for what it keeps in the keychain.
#[cfg(unix)]
const SYSTEM: &[&str] = &["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
#[cfg(not(unix))]
const SYSTEM: &[&str] = &[];

const WHAT: &str = "asking another program";

/// Starts them as processes of this one's.
pub struct SystemPrograms;

impl Programs for SystemPrograms {
    fn find(&self, name: &str, also: &[PathBuf]) -> Option<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let on_path = std::env::split_paths(&path).map(|folder| folder.join(name));
        let on_path: Vec<PathBuf> = on_path.filter(|it| it.is_absolute()).collect();
        on_path
            .into_iter()
            .chain(also.iter().cloned())
            .find(|it| is_program(it))
    }

    #[allow(clippy::disallowed_methods)] // this crate is where processes start
    fn ask(
        &self,
        program: &Path,
        words: &[&str],
        environment: &[(&str, &OsStr)],
        limit: Duration,
        longest: usize,
    ) -> Result<String, PlatformError> {
        let failed = |code| PlatformError::Failed { what: WHAT, code };
        let mut command = Command::new(program);
        command
            .args(words)
            .env_clear()
            .envs(environment.iter().copied())
            .env("PATH", path_for(program))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        lower(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| failed(error.raw_os_error()))?;
        // Read while it runs: a full pipe would stop it. One byte more says that it said more.
        let out = reader(child.stdout.take(), longest as u64 + 1);
        let code = wait(&mut child, limit)?;
        if code != Some(0) {
            return Err(failed(code));
        }
        // A program that it started and left behind may hold the pipe open.
        let text = out
            .recv_timeout(limit)
            .map_err(|_| PlatformError::TooSlow)?;
        if text.len() > longest {
            return Err(failed(None));
        }
        String::from_utf8(text).map_err(|_| failed(None))
    }
}

/// A file that may be run.
fn is_program(path: &Path) -> bool {
    let Ok(about) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        about.is_file() && about.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        about.is_file()
    }
}

/// Its own folder, where a tool installed by a manager of Python's keeps the program that runs
/// it, as it is found and where its link leads; then the system's.
fn path_for(program: &Path) -> OsString {
    let real = std::fs::canonicalize(program).ok();
    let own = [Some(program), real.as_deref()];
    let own = own.into_iter().flatten().filter_map(Path::parent);
    let mut folders: Vec<PathBuf> = vec![];
    for folder in own
        .map(Path::to_path_buf)
        .chain(SYSTEM.iter().map(PathBuf::from))
    {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    std::env::join_paths(folders).unwrap_or_default()
}

/// So that it makes way for what the person works with. On a Mac the daemon runs as a utility,
/// which what it starts is too.
#[cfg(unix)]
fn lower(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    // SAFETY: between the fork and the exec it only calls setpriority, which may be called
    // there, and takes no pointer.
    unsafe {
        command.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn lower(_: &mut Command) {}

#[allow(clippy::disallowed_methods)] // how long it took, not what time it is
fn wait(child: &mut Child, limit: Duration) -> Result<Option<i32>, PlatformError> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(ended)) => return Ok(ended.code()),
            Ok(None) if started.elapsed() <= limit => thread::sleep(Duration::from_millis(5)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PlatformError::TooSlow);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let code = error.raw_os_error();
                return Err(PlatformError::Failed { what: WHAT, code });
            }
        }
    }
}

fn reader(from: Option<impl Read + Send + 'static>, longest: u64) -> mpsc::Receiver<Vec<u8>> {
    let (tell, told) = mpsc::channel();
    let read = move || {
        let mut text = vec![];
        if let Some(from) = from {
            let _ = from.take(longest).read_to_end(&mut text);
        }
        let _ = tell.send(text);
    };
    // Without a thread there is no text, and whoever waits hears that.
    let _ = thread::Builder::new().spawn(read);
    told
}

// Two attributes, not `all(test, unix)`: clippy only lets tests unwrap under a plain `cfg(test)`.
#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("pacer-others-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn script(folder: &Path, name: &str, body: &str) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn it_has_only_what_it_is_given_and_nothing_to_read() {
        let folder = folder("env");
        let program = script(&folder, "tell", r#"echo "$HOME|$SECRET|$PATH"; cat"#);
        let home = [("HOME", OsStr::new("/home/acme"))];
        let said = SystemPrograms
            .ask(&program, &[], &home, LONG, 4096)
            .unwrap();
        let (given, path) = said.trim_end().rsplit_once('|').unwrap();
        assert_eq!(given, "/home/acme|");
        assert!(path.starts_with(&*folder.to_string_lossy()), "{path}");
        assert!(path.ends_with("/usr/bin:/bin:/usr/sbin:/sbin"), "{path}");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn too_much_a_bad_end_and_too_long_are_no_answer() {
        let folder = folder("bad");
        let much = script(&folder, "much", "head -c 5000 /dev/zero | tr '\\0' x");
        assert!(SystemPrograms.ask(&much, &[], &[], LONG, 4999).is_err());
        assert_eq!(
            SystemPrograms
                .ask(&much, &[], &[], LONG, 5000)
                .unwrap()
                .len(),
            5000
        );
        let fails = script(&folder, "fails", "echo '{}'; exit 2");
        let failed = SystemPrograms.ask(&fails, &[], &[], LONG, 100);
        assert!(matches!(
            failed,
            Err(PlatformError::Failed { code: Some(2), .. })
        ));
        let hangs = script(&folder, "hangs", "sleep 30");
        let hung = SystemPrograms.ask(&hangs, &[], &[], Duration::from_millis(100), 100);
        assert_eq!(hung, Err(PlatformError::TooSlow));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn it_is_found_on_the_path_or_where_else_it_is_said_to_be() {
        let folder = folder("find");
        let program = script(&folder, "acme-tool", "true");
        let plain = folder.join("plain");
        fs::write(&plain, "not a program").unwrap();
        assert_eq!(
            SystemPrograms.find("acme-tool", &[plain.clone(), program.clone()]),
            Some(program)
        );
        assert_eq!(SystemPrograms.find("acme-tool-nowhere", &[plain]), None);
        fs::remove_dir_all(folder).unwrap();
    }
}
