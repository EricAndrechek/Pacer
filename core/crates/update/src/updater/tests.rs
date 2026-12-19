use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use pacer_ports::testing::ManualClock;

use super::*;
use crate::network::tests::{Reply, Server, network};
use crate::signature::tests::Signers;
use crate::testing::{Folder, HOUR, NOW, feed, release};
use crate::{NetworkError, RECEIPT, Release};

/// A machine with version 0.1.0 installed by the script, and a server that has
/// whatever the test puts on it.
struct Machine {
    home: Folder,
    server: Server,
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    keys: Signers,
    clock: ManualClock,
}

const OLD: &str = "#!/bin/sh\necho pacer 0.1.0\n";
const NEW: &str = "#!/bin/sh\necho pacer 0.2.0\n";

impl Machine {
    fn new() -> Self {
        let files = Arc::<Mutex<BTreeMap<String, Vec<u8>>>>::default();
        let served = Arc::clone(&files);
        let machine = Self {
            home: Folder::new(),
            server: Server::new(move |path| match served.lock().unwrap().get(path) {
                Some(file) => Reply::Sends(file.clone()),
                None => Reply::head("404 Not Found"),
            }),
            files,
            keys: Signers::new(),
            clock: ManualClock::at(NOW),
        };
        fs::create_dir(machine.bin()).unwrap();
        fs::create_dir(machine.data()).unwrap();
        fs::write(machine.path(), OLD).unwrap();
        fs::set_permissions(machine.path(), fs::Permissions::from_mode(0o750)).unwrap();
        fs::write(
            machine.data().join(RECEIPT),
            machine.path().to_str().unwrap(),
        )
        .unwrap();
        machine
    }

    fn bin(&self) -> PathBuf {
        self.home.path().join("bin")
    }

    fn path(&self) -> PathBuf {
        self.bin().join("pacer")
    }

    fn data(&self) -> PathBuf {
        self.home.path().join("data")
    }

    fn put(&self, path: &str, file: impl Into<Vec<u8>>) {
        self.files.lock().unwrap().insert(path.into(), file.into());
    }

    fn offer(&self, version: &str, program: &str) -> Release {
        let path = format!("/{version}");
        self.put(&path, program);
        release(
            version,
            &format!("{}{path}", self.server.url),
            program.as_bytes(),
        )
    }

    fn publish(&self, feed: &Feed) {
        self.put("/stable.feed", self.keys.close(&feed.write().unwrap()));
    }

    fn run_as(&self, program: &Program, asked: Asked) -> Result<Outcome, UpdateError> {
        self.with(program, |updater| updater.run(asked))
    }

    fn with<T>(&self, program: &Program, work: impl Fn(&Updater<'_>) -> T) -> T {
        let feeds = ["/stable.feed", "/copy.feed"].map(|path| self.server.url.clone() + path);
        work(&Updater {
            program,
            running: "0.1.0".parse().unwrap(),
            receipt: &self.data().join(RECEIPT),
            data: &self.data(),
            keys: &self.keys.public(),
            channel: "stable",
            feeds: &feeds,
            machine: "machine",
            automatic: None,
            network: &network(&self.server),
            clock: &self.clock,
            try_out: &try_out,
        })
    }

    fn run(&self) -> Result<Outcome, UpdateError> {
        self.run_as(&Program::at(self.path()).unwrap(), Asked::ByItself)
    }

    /// Whatever happened: one whole program that runs, and nothing beside it.
    fn has_only(&self, program: &str) {
        let names: Vec<_> = fs::read_dir(self.bin())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["pacer"]);
        assert_eq!(fs::read_to_string(self.path()).unwrap(), program);
        let mode = self.path().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o750);
    }
}

#[allow(clippy::disallowed_methods)] // a test
fn try_out(program: &Path) -> Result<String, PlatformError> {
    let output = Command::new(program)
        .arg("--version")
        .output()
        .map_err(|error| PlatformError::Failed {
            what: "starting it",
            code: error.raw_os_error(),
        })?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn updated() -> Result<Outcome, UpdateError> {
    let to = "0.2.0".parse().unwrap();
    Ok(Outcome::Updated { to })
}

#[test]
fn one_version_becomes_the_next() {
    let machine = Machine::new();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    // Of an update that was killed.
    fs::write(machine.bin().join(".pacer-update-0123"), "half").unwrap();
    let program = Program::at(machine.path()).unwrap();

    let look = machine.with(&program, |updater| updater.look(Asked::ByItself));
    assert!(matches!(look, Ok(Choice::Take { .. })));
    assert!(!program.is_replaced());

    assert_eq!(machine.run_as(&program, Asked::ByItself), updated());
    machine.has_only(NEW);
    assert!(
        program.is_replaced(),
        "the daemon sees that it is an old one"
    );
    let again = machine.run_as(&program, Asked::ByPerson);
    assert_eq!(again, Err(UpdateError::AlreadyReplaced));
    machine.has_only(NEW);
}

#[test]
fn what_is_not_the_signed_build_is_thrown_away() {
    let machine = Machine::new();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    let status = |status| UpdateError::Network {
        what: "the new version",
        why: status,
    };
    for (file, error) in [
        (Some(NEW.replace("echo", "exec")), UpdateError::BuildNotOurs),
        (Some(NEW[..10].into()), status(NetworkError::WrongSize)),
        (Some(NEW.repeat(1000)), status(NetworkError::WrongSize)),
        (None, status(NetworkError::Status(404))),
    ] {
        machine.files.lock().unwrap().remove("/0.2.0");
        if let Some(file) = file {
            machine.put("/0.2.0", file);
        }
        assert_eq!(machine.run(), Err(error));
        machine.has_only(OLD);
    }
}

#[test]
fn a_build_that_does_not_run_or_is_another_version_is_thrown_away() {
    let machine = Machine::new();
    for program in [
        "#!/bin/sh\necho pacer 0.1.9\n",
        "#!/bin/sh\necho pacer\n",
        "#!/nowhere\n",
        "\u{7f}ELF for another machine",
    ] {
        machine.publish(&feed(vec![machine.offer("0.2.0", program)]));
        let version = "0.2.0".parse().unwrap();
        assert_eq!(machine.run(), Err(UpdateError::BuildDoesNotRun { version }));
        machine.has_only(OLD);
    }
}

#[test]
fn only_a_fresh_feed_of_ours_counts() {
    let machine = Machine::new();
    let good = feed(vec![machine.offer("0.2.0", NEW)]);
    let refused = |feed: String, error| {
        machine.put("/stable.feed", feed);
        assert_eq!(machine.run(), Err(error));
        machine.has_only(OLD);
    };
    let text = good.write().unwrap();
    refused(text.clone(), UpdateError::FeedNotOurs);
    refused(Signers::new().close(&text), UpdateError::FeedNotOurs);
    let tampered = machine.keys.close(&text).replace("0.2.0", "0.2.1");
    refused(tampered, UpdateError::FeedNotOurs);

    let signed = |change: fn(&mut Feed)| {
        let mut feed = good.clone();
        change(&mut feed);
        machine.keys.close(&feed.write().unwrap())
    };
    refused(
        signed(|feed| feed.channel = "beta".into()),
        UpdateError::FeedOfAnotherChannel,
    );
    refused(signed(|feed| feed.expires = NOW), UpdateError::FeedExpired);
    refused(signed(|feed| feed.format = 2), UpdateError::FeedTooNew);

    // Seen once, a newer feed makes every older one worthless.
    machine.put(
        "/stable.feed",
        signed(|feed| {
            feed.issued.0 += HOUR;
            feed.releases.clear();
        }),
    );
    let newest = Choice::Newest { pulled: false };
    assert_eq!(machine.run(), Ok(Outcome::Nothing(newest)));
    refused(signed(|_| ()), UpdateError::FeedOlder);

    // The second address helps when the first has nothing good.
    machine.put("/copy.feed", signed(|feed| feed.issued.0 += 2 * HOUR));
    assert_eq!(machine.run(), updated());
    machine.has_only(NEW);
}

#[test]
fn who_is_updated() {
    let machine = Machine::new();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    let by_hand = || Ok(Outcome::NotAllowed(Origin::ByHand));

    // The script's note names another program, or a link that something else made.
    let program = Program::at(machine.path()).unwrap();
    fs::write(machine.data().join(RECEIPT), "/somewhere/else/pacer\n").unwrap();
    assert_eq!(machine.run_as(&program, Asked::ByItself), by_hand());
    let link = machine.home.path().join("pacer");
    symlink(machine.path(), &link).unwrap();
    fs::write(machine.data().join(RECEIPT), link.to_str().unwrap()).unwrap();
    assert_eq!(machine.run_as(&program, Asked::ByItself), by_hand());
    assert_eq!(machine.server.requests.lock().unwrap().len(), 0);
    machine.has_only(OLD);

    // The folder it is in may be reached through a link.
    let folder = machine.home.path().join("link");
    symlink(machine.bin(), &folder).unwrap();
    let note = format!("{}/pacer\n", folder.display());
    fs::write(machine.data().join(RECEIPT), note).unwrap();
    assert_eq!(machine.run_as(&program, Asked::ByItself), updated());
    machine.has_only(NEW);
    assert!(link.is_symlink());
}

#[test]
fn a_folder_we_may_not_write_in_stops_it_before_the_download() {
    let machine = Machine::new();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    let mode = |mode| fs::set_permissions(machine.bin(), fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    // Root may write anywhere; the containers test it as someone else.
    let is_root = fs::write(machine.bin().join("probe"), "").is_ok();
    let result = machine.run();
    mode(0o700).unwrap();
    if is_root {
        return;
    }
    assert!(
        matches!(result, Err(UpdateError::Disk { .. })),
        "{result:?}"
    );
    assert_eq!(machine.server.requests.lock().unwrap().len(), 1, "the feed");
    machine.has_only(OLD);
}

#[test]
fn two_at_once() {
    let machine = Machine::new();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    let program = Program::at(machine.path()).unwrap();
    let lock = Lock(File::create(machine.data().join(LOCK)).unwrap());
    lock.0.try_lock().unwrap();
    assert_eq!(machine.run(), Err(UpdateError::Busy));
    drop(lock);

    // Without the lock: what another put there while we were downloading stays.
    let newer = "#!/bin/sh\necho pacer 0.3.0\n";
    let path = machine.path();
    let other = move |new: &Path| {
        fs::write(path.with_extension("other"), newer).unwrap();
        fs::set_permissions(
            path.with_extension("other"),
            fs::Permissions::from_mode(0o750),
        )
        .unwrap();
        fs::rename(path.with_extension("other"), &path).unwrap();
        try_out(new)
    };
    let result = machine.with(&program, |updater| {
        Updater {
            try_out: &other,
            ..*updater
        }
        .run(Asked::ByPerson)
    });
    assert_eq!(result, Err(UpdateError::AlreadyReplaced));
    machine.has_only(newer);
}

/// Found in a run of these tests: a process that another thread is starting has a copy of
/// every open file for a moment, and a lock that was only closed lasted as long.
#[test]
#[allow(clippy::disallowed_methods)] // a test
fn a_lock_is_free_at_once_while_others_start_programs() {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let machine = Machine::new();
    let program = Program::at(machine.path()).unwrap();
    let over = AtomicBool::new(false);
    let busy = std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                while !over.load(Relaxed) {
                    Command::new("true").status().unwrap();
                }
            });
        }
        let taken = machine.with(&program, |updater| {
            (0..2_000).filter(|_| updater.lock().is_err()).count()
        });
        over.store(true, Relaxed);
        taken
    });
    assert_eq!(busy, 0);
}

#[test]
fn what_an_update_writes_in_the_data_folder_is_for_the_person_alone() {
    let machine = Machine::new();
    // As an older version left it, with the umask of an Ubuntu.
    fs::write(machine.data().join(LOCK), "").unwrap();
    fs::set_permissions(machine.data().join(LOCK), fs::Permissions::from_mode(0o664)).unwrap();
    machine.publish(&feed(vec![machine.offer("0.2.0", NEW)]));
    assert!(machine.run().is_ok());
    for name in [LOCK, SEEN] {
        let mode = machine
            .data()
            .join(name)
            .metadata()
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}
