//! `pacer update`, and what a daemon does when another version takes its place. Real
//! versions, with a server to get them from, meet in `core/install/test/`; nothing here
//! goes to the network.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use std::fs;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::{Daemon, Home, OPUS, PACER, line, wait_for};

/// A program of its own, as an update replaces it.
fn install(at: &Path) {
    let new = at.with_extension("new");
    common::put_program(Path::new(PACER), &new);
    fs::rename(new, at).unwrap();
}

fn ends(daemon: &mut Daemon) -> String {
    let mut ended = None;
    wait_for("the daemon to end", || {
        ended = daemon.process.try_wait().unwrap();
        ended.is_some()
    });
    assert_eq!(ended.unwrap().code(), Some(0));
    assert!(!daemon.socket.exists());
    // Nobody is told of it as of one that fell over.
    let fell_over = daemon.socket.with_file_name("daemon.running");
    assert_eq!(fs::read_to_string(fell_over).unwrap(), "");
    daemon.log()
}

#[test]
fn a_daemon_ends_when_its_program_is_replaced() {
    let home = Home::new();
    let program = home.path("bin/pacer");
    install(&program);
    let write = |id| {
        let line = line("2026-03-01T12:00:00.000", id, OPUS, "/work/acme");
        home.transcript("acme/s1.jsonl", &[line]);
    };
    write("1");
    let mut daemon = Daemon::of(&program, &home);
    daemon.wait_until_up_to_date();
    install(&program);
    write("2");
    assert_eq!(
        ends(&mut daemon),
        "Another version of Pacer was put in the place of this one, which ends now. A service \
         starts the new one; without a service, start it yourself.\n"
    );
    let next = Daemon::of(&program, &home);
    next.wait_until_up_to_date();
    assert_eq!(home.requests(), 2);
}

/// As Homebrew does it: each version in its folder, and links that lead to the latest.
#[test]
fn a_daemon_ends_when_its_link_leads_to_another_version() {
    let home = Home::new();
    let version = |number: &str| -> PathBuf {
        let program = home.path(&format!("Cellar/pacer/{number}/bin/pacer"));
        install(&program);
        program
    };
    let link = home.path("bin/pacer");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(version("0.1.0"), &link).unwrap();
    let mut daemon = Daemon::of(&link, &home);
    let second = version("0.2.0");
    fs::remove_file(&link).unwrap();
    symlink(second, &link).unwrap();
    assert!(ends(&mut daemon).starts_with("Another version of Pacer "));
}

#[test]
fn a_daemon_that_is_too_old_for_the_store_stays_and_says_so() {
    let home = Home::new();
    let program = home.path("bin/pacer");
    install(&program);
    assert_eq!(home.requests(), 0);
    // `user_version`, where SQLite keeps it.
    let store = fs::read_dir(home.data()).unwrap().flatten();
    let mut store = store.filter(|file| file.path().extension() == Some("sqlite".as_ref()));
    let file = fs::File::options();
    let mut file = file.clone().write(true).open(store.next().unwrap().path());
    let file = file.as_mut().unwrap();
    file.seek(SeekFrom::Start(60)).unwrap();
    file.write_all(&9_999_u32.to_be_bytes()).unwrap();

    let mut daemon = home.command_of(&program, "daemon");
    let mut daemon = daemon.stderr(Stdio::piped()).spawn().unwrap();
    let mut log = BufReader::new(daemon.stderr.take().unwrap()).lines();
    let said = log.next().unwrap().unwrap();
    assert!(said.ends_with(" was written by a newer Pacer. Update this one to read it."));
    assert_eq!(daemon.try_wait().unwrap(), None);
    install(&program);
    assert_eq!(daemon.wait().unwrap().code(), Some(0));
    assert!(log.next().is_none(), "it says it once");
}

#[test]
fn a_daemon_that_cannot_use_its_store_stays_and_goes_on_by_itself() {
    let home = Home::new();
    let program = home.path("bin/pacer");
    install(&program);
    home.transcript(
        "acme/s1.jsonl",
        &[line("2026-03-01T12:00:00.000", "1", OPUS, "/w")],
    );
    assert_eq!(home.requests(), 1);
    let found = fs::read_dir(home.data())
        .unwrap()
        .flatten()
        .map(|file| file.path());
    let store = found
        .into_iter()
        .find(|path| path.extension() == Some("sqlite".as_ref()));
    let store = store.unwrap();
    let good = fs::read(&store).unwrap();
    fs::write(&store, vec![b'x'; 4096]).unwrap();

    let mut daemon = home.command_of(&program, "daemon");
    let mut daemon = daemon
        .env("PACER_TEST_LOOK_AGAIN_MS", "300")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(daemon.stderr.take().unwrap()).lines();
    let said = log.next().unwrap().unwrap();
    assert!(said.contains("cannot be"), "{said}");
    // It looks again, many times, and does not end or say it again.
    std::thread::sleep(std::time::Duration::from_millis(2_000));
    assert_eq!(daemon.try_wait().unwrap(), None);

    // In one step: it looks meanwhile, and half a file is another fault, which it says.
    let whole = store.with_extension("good");
    fs::write(&whole, good).unwrap();
    fs::rename(&whole, &store).unwrap();
    let mut said = log.next().unwrap().unwrap();
    // Once in hundreds of runs, on Linux, a look at just that moment found the file to be
    // "another program's database", and nobody could make it happen again (#846). What counts
    // is that it goes on: one other fault may be said before, and is shown here, past the
    // harness, which keeps what a test prints to itself when it passes.
    if common::untimed(&said).starts_with("The store in ") {
        writeln!(io::stderr(), "said while the store was put back: {said}").unwrap();
        said = log.next().unwrap().unwrap();
    }
    assert!(
        common::untimed(&said).starts_with("Answering at "),
        "{said}"
    );
    assert_eq!(daemon.try_wait().unwrap(), None);
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}

#[test]
fn a_daemon_that_cannot_use_its_store_ends_when_its_program_is_replaced() {
    let home = Home::new();
    let program = home.path("bin/pacer");
    install(&program);
    assert_eq!(home.requests(), 0);
    let found = fs::read_dir(home.data())
        .unwrap()
        .flatten()
        .map(|file| file.path());
    let store = found
        .into_iter()
        .find(|path| path.extension() == Some("sqlite".as_ref()));
    fs::write(store.unwrap(), vec![b'x'; 4096]).unwrap();

    let mut daemon = home.command_of(&program, "daemon");
    let mut daemon = daemon
        .env("PACER_TEST_LOOK_AGAIN_MS", "300")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(daemon.stderr.take().unwrap()).lines();
    assert!(log.next().unwrap().is_ok());
    assert_eq!(daemon.try_wait().unwrap(), None);
    install(&program);
    assert_eq!(daemon.wait().unwrap().code(), Some(0));
    assert!(log.next().is_none(), "it says it once");
}

#[cfg(not(feature = "self-update"))]
#[test]
fn a_program_that_was_not_released_by_us_says_who_updates_it() {
    let home = Home::new();
    let says = "This Pacer does not update itself. Install the new version the way you installed \
                this one.\n";
    for line in ["update", "update --check", "update --automatic on"] {
        let output = home.run(line);
        assert_eq!(output.status.code(), Some(1), "{line}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("pacer: {says}")
        );
    }
    assert_eq!(home.text("update --automatic"), says);
    assert!(!home.data().exists());
}

#[cfg(feature = "self-update")]
#[test]
fn automatic_updates_can_be_turned_on_and_off() {
    let home = Home::new();
    let program = home.path("bin/pacer");
    install(&program);
    let pacer = |line: &str| common::answer(&home.command_of(&program, line).output().unwrap());
    let asks = || pacer("update --automatic");
    let by_hand = "Automatic updates are off, as the install script did not put this Pacer here. \
                   `pacer update --automatic on` turns them on.\n";
    assert_eq!(asks(), by_hand);
    assert!(!home.data().exists(), "asking makes nothing");
    let can_run_one = cfg!(target_os = "macos") || Path::new("/run/systemd/system").is_dir();
    let nobody = match can_run_one {
        true => {
            "Automatic updates are on. It updates itself once `pacer setup` has added its \
             background service; until then, `pacer update` updates it.\n"
        }
        false => {
            "Automatic updates are on, but only the daemon looks for them, and without systemd \
             `pacer setup` adds none. `pacer update` updates it.\n"
        }
    };
    let off = "Automatic updates are off. `pacer update` updates it.\n";
    for (turn, says) in [("on", nobody), ("off", off), ("on", nobody), ("off", off)] {
        assert_eq!(pacer(&format!("update --automatic {turn}")), says);
        assert_eq!(asks(), says);
    }

    // The install script's note is where the script writes it, whatever PACER_DATA_DIR
    // says, and what somebody chose counts more.
    let note = home.path(match cfg!(target_os = "macos") {
        true => "Library/Application Support/pacer-core/installed-by-script",
        false => ".local/share/pacer/installed-by-script",
    });
    fs::create_dir_all(note.parent().unwrap()).unwrap();
    fs::write(&note, format!("{}\n", program.display())).unwrap();
    assert_eq!(asks(), off);
    let other = Home::new();
    fs::rename(home.data(), other.path("aside")).unwrap();
    assert_eq!(asks(), nobody);
    let _daemon = Daemon::of(Path::new(PACER), &home);
    assert_eq!(
        asks(),
        "Automatic updates are on. The daemon looks every 6 hours.\n"
    );
}
