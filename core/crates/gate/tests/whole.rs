//! Where the daemon does not run it, the small program runs the whole one in its own place: the
//! same process, words, variables, folder and input, and the whole one's end. A stand-in for
//! the whole program says what it was given. What the daemon runs, and how that compares with
//! the whole program, is tested with the whole program (`crates/pacer/tests/handed.rs`).

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const SMALL: &str = env!("CARGO_BIN_EXE_pacer-gate");

/// A folder of its own, removed when the test is done. Nothing in it is a data folder of
/// anybody's.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "pacer-gate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    fn path(&self, inside: &str) -> PathBuf {
        self.0.join(inside)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The small program in `folder`, by `cp`, as Linux starts no program that this process may
/// still have open for writing.
fn small_in(folder: &Path) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let at = folder.join("pacer-gate");
    assert!(
        Command::new("cp")
            .arg(SMALL)
            .arg(&at)
            .status()
            .unwrap()
            .success()
    );
    at
}

/// A stand-in for the whole program at `at`: it says its name, words, a variable, its folder
/// and its input, and ends with 7.
fn stand_in(at: &Path) {
    let script = "#!/bin/sh\nprintf '%s\\n' \"$0\" \"$@\" \"$PACE_MODEL\" \"$(pwd -P)\"\ncat\necho to-err >&2\nexit 7\n";
    fs::write(at, script).unwrap();
    fs::set_permissions(at, fs::Permissions::from_mode(0o700)).unwrap();
}

/// Runs `program` with `words`, in a home and data folder of `scratch`'s, with `input`.
fn run(scratch: &Scratch, program: &Path, words: &[&str]) -> (Option<i32>, String, String) {
    run_with(scratch, program, words, &[])
}

/// The same, with these variables too.
fn run_with(
    scratch: &Scratch,
    program: &Path,
    words: &[&str],
    set: &[(&str, &Path)],
) -> (Option<i32>, String, String) {
    let folder = scratch.path("work");
    fs::create_dir_all(&folder).unwrap();
    let mut command = Command::new(program);
    command
        .args(words)
        .env_clear()
        .env("HOME", scratch.path("home"))
        .env("PACER_DATA_DIR", scratch.path("data"))
        .env("PACE_MODEL", "opus")
        .env("PACER_TEST_GATE_TOLD", scratch.path("told"))
        .envs(set.iter().copied())
        .current_dir(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    // It can have ended before this without a look at it, as a stand-in that finds no `cat`.
    match child.stdin.take().unwrap().write_all(b"given\n") {
        Err(error) if error.kind() == ErrorKind::BrokenPipe => {}
        written => written.unwrap(),
    }
    let done = child.wait_with_output().unwrap();
    (
        done.status.code(),
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
    )
}

fn told(scratch: &Scratch) -> String {
    let text = fs::read_to_string(scratch.path("told")).unwrap_or_default();
    let _ = fs::remove_file(scratch.path("told"));
    text.lines()
        .map(|line| line.split('\t').next().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn without_a_daemon_the_whole_program_runs_in_its_place() {
    let scratch = Scratch::new();
    let bin = scratch.path("bin");
    let small = small_in(&bin);
    let whole = bin.join("pacer");
    stand_in(&whole);
    let work = scratch.path("work");
    for (words, why) in [
        (&["gate", "--model", "opus"][..], "whole: no daemon"),
        (&["status", "--hold"], "whole: no daemon"),
        (
            &["wait", "--model", "opus"],
            "whole: not a command that is handed on",
        ),
        (
            &["gate", "--frobnicate"],
            "whole: not a command that is handed on",
        ),
        (&[], "whole: not a command that is handed on"),
    ] {
        let mut said = vec![whole.display().to_string()];
        said.extend(words.iter().map(|word| (*word).to_owned()));
        said.extend([
            "opus".to_owned(),
            work.display().to_string(),
            "given".to_owned(),
        ]);
        let expected = (Some(7), said.join("\n") + "\n", "to-err\n".to_owned());
        assert_eq!(run(&scratch, &small, words), expected, "{words:?}");
        assert_eq!(told(&scratch), why, "{words:?}");
    }
    // Through a link to it, as Homebrew and the app's command folder have it: the one beside
    // the file that the link leads to.
    let link = scratch.path("elsewhere/pacer-gate");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&small, &link).unwrap();
    let (code, out, _) = run(&scratch, &link, &["gate"]);
    assert_eq!(code, Some(7));
    assert!(out.starts_with(&format!("{}\n", whole.display())), "{out}");
}

/// In an app for a Mac `Pacer` is the app, which a Mac does not tell from `pacer`: there only
/// `pacerd` is the whole program.
#[test]
fn in_an_app_the_whole_program_is_pacerd() {
    let scratch = Scratch::new();
    let folder = scratch.path("Pacer.app/Contents/MacOS");
    let small = small_in(&folder);
    stand_in(&folder.join("pacer"));
    let (code, out, err) = run(&scratch, &small, &["gate"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert_eq!(
        err,
        "pace: no Pacer to ask — there is no pacer beside pacer-gate. Proceeding ungated.\n"
    );
    stand_in(&folder.join("pacerd"));
    let (code, out, _) = run(&scratch, &small, &["gate"]);
    assert_eq!(code, Some(7));
    assert!(
        out.starts_with(&format!("{}\n", folder.join("pacerd").display())),
        "{out}"
    );
}

/// Where the system does not say where it is, as on Linux with no `/proc`, the path that it was
/// started by does, through links: the whole program beside it runs, whatever `PATH` has.
#[test]
fn where_the_system_does_not_say_where_it_is_the_path_it_was_started_by_does() {
    let scratch = Scratch::new();
    let bin = scratch.path("bin");
    let small = small_in(&bin);
    let whole = bin.join("pacer");
    stand_in(&whole);
    let skill = scratch.path("skill");
    fs::create_dir_all(&skill).unwrap();
    let link = skill.join("pacer");
    std::os::unix::fs::symlink(&small, &link).unwrap();
    let unknown = [
        ("PACER_TEST_GATE_UNKNOWN", Path::new("1")),
        ("PATH", Path::new("/nowhere")),
    ];
    for program in [&small, &link] {
        let (code, out, _) = run_with(&scratch, program, &["gate"], &unknown);
        assert_eq!(code, Some(7), "{}", program.display());
        assert!(out.starts_with(&format!("{}\n", whole.display())), "{out}");
    }
    assert_eq!(told(&scratch), "whole: no daemon\nwhole: no daemon");
}

/// Where that does not tell either, it runs the `pacer` in `PATH`, and only once: one found
/// there that starts this program again, as the skill's script does, is not looked for again,
/// and the gate goes on ungated.
#[test]
fn where_it_cannot_tell_where_it_is_it_runs_the_pacer_in_path_once() {
    let scratch = Scratch::new();
    let small = small_in(&scratch.path("bin"));
    let path = scratch.path("path");
    fs::create_dir_all(&path).unwrap();
    let whole = path.join("pacer");
    stand_in(&whole);
    let unknown = [("PACER_TEST_GATE_UNKNOWN", Path::new("1")), ("PATH", &path)];
    let (code, out, _) = run_with(&scratch, &small, &["gate"], &unknown);
    assert_eq!(code, Some(7));
    assert!(out.starts_with(&format!("{}\n", whole.display())), "{out}");
    assert_eq!(
        told(&scratch),
        "whole: this program cannot tell where it is"
    );

    let again = format!("#!/bin/sh\nexec '{}' \"$@\"\n", small.display());
    fs::write(&whole, again).unwrap();
    let (code, out, err) = run_with(&scratch, &small, &["gate"], &unknown);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert_eq!(
        err,
        "pace: no Pacer to ask — pacer-gate cannot tell where it is, and the pacer in PATH \
         started it. Proceeding ungated.\n"
    );
    let why = "whole: this program cannot tell where it is";
    assert_eq!(told(&scratch), format!("{why}\n{why}"));
}
