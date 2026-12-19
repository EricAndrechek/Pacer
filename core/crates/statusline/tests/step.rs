//! Runs the step as Claude Code does: through `sh -c`, with the JSON on a socket.

// Starting programs is what this file is for, and all of it is tests.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const STEP: &str = env!("CARGO_BIN_EXE_pacer-statusline");

const SESSION: &str = "11111111-2222-3333-4444-555555555555";

/// A folder for one test, gone at the end.
struct Pacer(PathBuf);

impl Pacer {
    /// With an inbox, as Pacer makes it.
    fn new(name: &str) -> Self {
        let folder = Self::without_inbox(name);
        fs::create_dir(folder.0.join("inbox")).unwrap();
        folder
    }

    fn without_inbox(name: &str) -> Self {
        let place = std::env::temp_dir().join(format!("sl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&place);
        fs::create_dir(&place).unwrap();
        Self(place)
    }

    fn inbox(&self) -> Vec<(String, Vec<u8>)> {
        let mut found: Vec<_> = fs::read_dir(self.0.join("inbox"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .map(|path| {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                (name, fs::read(&path).unwrap())
            })
            .collect();
        found.sort();
        found
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0.join("inbox"), Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn input(session: &str, more: usize) -> Vec<u8> {
    input_at(session, more, 41)
}

fn input_at(session: &str, more: usize, used: u32) -> Vec<u8> {
    let filler = "x".repeat(more);
    format!(
        r#"{{"session_id":"{session}","cwd":"/w/{filler}","rate_limits":{{"a":{{"used_percentage":{used}}}}}}}{}"#,
        "\n"
    )
    .into_bytes()
}

/// Runs a shell line as Claude Code runs a statusline, writing while it runs.
fn shell(line: &str, input: &[u8]) -> Output {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let child = Command::new("/bin/sh")
        .args(["-c", line])
        .stdin(OwnedFd::from(theirs))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        // A command that ends without reading closes the socket: that is its right.
        let _ = (&ours).write_all(&input);
    });
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

/// What setup writes: the step in front of the user's own command.
fn in_front(step: &str, folder: &Path, command: &str) -> String {
    let folder = folder.display();
    format!("[ -x '{step}' ] && '{step}' '{folder}'; {command}")
}

#[test]
fn the_users_command_gets_every_byte_whatever_the_input_is() {
    let pacer = Pacer::new("bytes");
    let inputs: [Vec<u8>; 7] = [
        input("a", 0),
        input("b", 9_000),
        input("c", 3_000_000),
        b"".to_vec(),
        b"{\"cut in the".to_vec(),
        b"\0\xff\"rate_limits\"\n\n".to_vec(),
        vec![b'['; 200_000],
    ];
    for input in inputs {
        let output = shell(&in_front(STEP, &pacer.0, "cat; echo end; exit 3"), &input);
        assert_eq!(output.stdout, [input.as_slice(), b"end\n"].concat());
        assert_eq!(output.stderr, b"");
        assert_eq!(output.status.code(), Some(3), "the user's own exit code");
    }
}

#[test]
fn the_users_command_runs_when_the_step_is_missing_or_broken() {
    let pacer = Pacer::new("broken");
    let broken = pacer.0.join("step");
    let path = broken.to_str().unwrap().to_owned();
    let line = in_front(&path, &pacer.0, "cat");
    let seen = input("a", 0);

    assert_eq!(shell(&line, &seen).stdout, seen, "missing");
    for (what, program) in [
        ("cut short", fs::read(STEP).unwrap()[..5_000].to_vec()),
        ("empty", Vec::new()),
        ("not a program", vec![0xff; 4_096]),
        ("killed", b"#!/bin/sh\nkill -9 $$\n".to_vec()),
        ("failing", b"#!/bin/sh\nexit 1\n".to_vec()),
    ] {
        fs::write(&broken, program).unwrap();
        fs::set_permissions(&broken, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(shell(&line, &seen).stdout, seen, "{what}");
    }
    fs::set_permissions(&broken, Permissions::from_mode(0o600)).unwrap();
    assert_eq!(shell(&line, &seen).stdout, seen, "not executable");
}

#[test]
fn alone_it_prints_nothing() {
    let pacer = Pacer::new("alone");
    let output = shell(
        &format!("'{STEP}' '{}'", pacer.0.display()),
        &input("a", 10),
    );
    assert!(output.status.success());
    assert_eq!((output.stdout, output.stderr), (vec![], vec![]));
    assert_eq!(pacer.inbox().len(), 1);
}

/// On macOS a socket holds 8 KB unless its maker asks for more, as Claude Code's does and
/// this test's does not.
#[cfg(target_os = "linux")]
#[test]
fn a_long_input_is_kept_whole() {
    let pacer = Pacer::new("long");
    let long = input(SESSION, 100_000);
    shell(&format!("'{STEP}' '{}'", pacer.0.display()), &long);
    assert_eq!(pacer.inbox()[0].1, long);
}

/// Most redraws show the limits as they were. They look at the file and write nothing,
/// or Pacer would be woken several times a second by each session.
#[test]
fn only_what_is_new_is_written() {
    let pacer = Pacer::new("again");
    let line = format!("'{STEP}' '{}'", pacer.0.display());
    let is_kept = |input: &[u8]| pacer.inbox().iter().any(|(_, kept)| kept == input);

    // Everything but the limits moves at each redraw.
    for redraw in 0..20 {
        shell(&line, &input_at(SESSION, redraw, 41));
    }
    assert!(is_kept(&input_at(SESSION, 0, 41)));
    // Two if a slot ended meanwhile.
    assert!(pacer.inbox().len() <= 2);

    // A limit that moved is there at once: the session may end with it.
    for used in [42, 43, 100] {
        let moved = input_at(SESSION, 5, used);
        shell(&line, &moved);
        assert!(is_kept(&moved), "{used}");
    }

    // One that stays is told again after a minute, and when the clock was set back.
    for (redraw, ago) in [(6, 61), (7, -90)] {
        for (name, _) in pacer.inbox() {
            let path = pacer.0.join("inbox").join(name);
            let file = fs::File::options().append(true).open(path).unwrap();
            let time = file.metadata().unwrap().modified().unwrap();
            let by = Duration::from_secs(u64::from(i32::unsigned_abs(ago)));
            let time = if ago > 0 { time - by } else { time + by };
            file.set_modified(time).unwrap();
        }
        let again = input_at(SESSION, redraw, 100);
        shell(&line, &again);
        assert!(is_kept(&again), "{ago}");
    }
}

#[test]
fn the_inbox_keeps_the_last_of_each_session_for_its_owner_only() {
    let pacer = Pacer::new("inbox");
    let one = SESSION;
    let two = "99999999-2222-3333-4444-555555555555";
    let line = format!("'{STEP}' '{}'", pacer.0.display());
    for sent in [input(one, 0), input(two, 1), input_at(one, 2, 42)] {
        shell(&line, &sent);
    }
    let kept = pacer.inbox();
    // A third name if a slot ended between two of them.
    assert!((2..=3).contains(&kept.len()));
    for expected in [input(two, 1), input_at(one, 2, 42)] {
        assert!(kept.iter().any(|(_, bytes)| *bytes == expected));
    }
    for (name, _) in kept {
        assert!(name.starts_with("statusline-") && name.ends_with(".json"));
        let file = fs::metadata(pacer.0.join("inbox").join(name)).unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn without_limits_there_is_nothing_to_keep() {
    let pacer = Pacer::new("none");
    shell(
        &format!("'{STEP}' '{}'", pacer.0.display()),
        b"{\"session_id\":\"a\"}\n",
    );
    assert_eq!(pacer.inbox(), []);
}

#[test]
fn it_makes_no_folder_and_minds_none_it_may_not_write() {
    let pacer = Pacer::without_inbox("nofolder");
    let line = in_front(STEP, &pacer.0, "cat");
    let seen = input("a", 0);
    assert_eq!(shell(&line, &seen).stdout, seen);
    assert_eq!(fs::read_dir(&pacer.0).unwrap().count(), 0);

    let pacer = Pacer::new("readonly");
    let line = in_front(STEP, &pacer.0, "cat");
    fs::set_permissions(pacer.0.join("inbox"), Permissions::from_mode(0o500)).unwrap();
    let output = shell(&line, &seen);
    assert_eq!((output.stdout, output.stderr), (seen, vec![]));

    let long = PathBuf::from(format!("/{}", "long/".repeat(1_000)));
    let output = shell(&in_front(STEP, &long, "cat"), b"x");
    assert_eq!((output.stdout, output.stderr), (b"x".to_vec(), vec![]));
}

#[test]
fn a_folder_that_is_not_a_whole_path_is_not_written_into() {
    let pacer = Pacer::new("relative");
    let seen = input("a", 0);
    let output = shell(
        &format!("cd '{}' && '{STEP}' inbox/..", pacer.0.display()),
        &seen,
    );
    assert_eq!(output.stderr, vec![]);
    assert_eq!(pacer.inbox(), []);
    // The same folder, said whole, is where it writes.
    shell(&format!("'{STEP}' '{}'", pacer.0.display()), &seen);
    assert_eq!(pacer.inbox().len(), 1);
}

#[test]
fn a_file_left_by_a_killed_step_is_in_the_way_once() {
    let pacer = Pacer::new("left");
    let line = format!("'{STEP}' '{}'", pacer.0.display());
    let seen = input("a", 0);
    shell(&line, &seen);
    let (name, _) = pacer.inbox().remove(0);
    let inbox = pacer.0.join("inbox");
    fs::remove_file(inbox.join(&name)).unwrap();
    fs::write(inbox.join(format!(".{name}")), b"{\"cut").unwrap();
    shell(&line, &seen);
    shell(&line, &seen);
    let kept = pacer.inbox();
    assert!(kept.iter().all(|(_, bytes)| *bytes == seen), "{kept:?}");
}

#[test]
fn many_at_once_leave_whole_files_and_not_too_many() {
    let pacer = Pacer::new("many");
    let line = format!("'{STEP}' '{}'", pacer.0.display());
    std::thread::scope(|threads| {
        for thread in 0..8 {
            let line = &line;
            threads.spawn(move || {
                for session in 0..25 {
                    let name = format!("{thread:08}-{session:04}-4444-4444-555555555555");
                    shell(line, &input(&name, thread * 300));
                }
            });
        }
    });
    let kept = pacer.inbox();
    assert!((30..=128).contains(&kept.len()), "{}", kept.len());
    for (name, bytes) in kept {
        assert!(bytes.ends_with(b"}}}\n"), "{name} is not whole");
    }
}

/// Only a socket can be looked at without taking what is in it.
#[test]
fn any_other_input_is_left_alone() {
    let pacer = Pacer::new("other");
    let line = in_front(STEP, &pacer.0, "cat");
    let seen = input("a", 0);
    let file = pacer.0.join("input");
    fs::write(&file, &seen).unwrap();

    let run = |stdin: Stdio| {
        let mut child = Command::new("/bin/sh")
            .args(["-c", &line])
            .stdin(stdin)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(mut pipe) = child.stdin.take() {
            pipe.write_all(&seen).unwrap();
        }
        let mut got = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut got).unwrap();
        assert!(child.wait().unwrap().success());
        got
    };
    assert_eq!(run(Stdio::from(fs::File::open(&file).unwrap())), seen);
    assert_eq!(run(Stdio::piped()), seen);
    assert_eq!(run(Stdio::null()), b"");
    assert_eq!(shell(&format!("exec <&-; {line}"), &seen).stdout, b"");
    assert_eq!(pacer.inbox(), []);
}
