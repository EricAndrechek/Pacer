//! Stands in for `pacer` where the updater is attacked (`core/install/test/machine.sh`):
//! the feed and the keys it trusts can be set when it runs, which the real one must never
//! allow. Its version is set at build time with `PACER_VERSION`.

#![allow(clippy::disallowed_methods)] // it has no platform crate

// The same file and not a copy: this crate may not use the platform crate.
#[path = "../../../platform-native/src/programs.rs"]
mod programs;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pacer_domain::UtcMs;
use pacer_ports::Clock;
use pacer_update::{
    Asked, Choice, Network, Origin, Outcome, Program, RECEIPT, TrustedKeys, UpdateError, Updater,
    Version, feed_addresses,
};

const VERSION: &str = match option_env!("PACER_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("--version") => println!("pacer {VERSION}"),
        // The install script asks this, and the real one has something to say.
        Some("update") if arguments.iter().any(|it| it == "--finish") => {}
        // Nor did it change anything that --uninstall would have it take back.
        Some("setup") => {}
        Some("update") => {
            let has = |name: &str| arguments.iter().any(|argument| argument == name);
            let asked = if has("--by-itself") {
                Asked::ByItself
            } else {
                Asked::ByPerson
            };
            let Some(program) = running() else {
                return ExitCode::FAILURE;
            };
            return match update(&program, asked, has("--check")) {
                Ok(says) => {
                    println!("{says}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    println!("not updated: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => println!("stand_in --version | update [--by-itself] [--check]"),
    }
    ExitCode::SUCCESS
}

fn running() -> Option<Program> {
    Program::running()
        .inspect_err(|error| println!("cannot find my own file: {error}"))
        .ok()
}

fn update(program: &Program, asked: Asked, only_look: bool) -> Result<String, UpdateError> {
    let running: Version = VERSION.parse().map_err(|_| UpdateError::AlreadyReplaced)?;
    let feeds = match env::var("PACER_TEST_FEEDS") {
        Ok(feeds) => feeds.split(' ').map(str::to_owned).collect(),
        Err(_) => feed_addresses("stable").to_vec(),
    };
    let updater = Updater {
        program,
        running,
        receipt: &data().join(RECEIPT),
        data: &data(),
        keys: &keys(),
        channel: "stable",
        feeds: &feeds,
        machine: &env::var("PACER_TEST_MACHINE").unwrap_or_default(),
        automatic: match env::var("PACER_TEST_AUTOMATIC").as_deref() {
            Ok("on") => Some(true),
            Ok("off") => Some(false),
            _ => None,
        },
        network: &Network::new(running),
        clock: &SystemClock,
        try_out: &programs::version_of,
    };
    if only_look {
        return Ok(choice(updater.look(asked)?));
    }
    Ok(match updater.run(asked)? {
        Outcome::Updated { to } => format!("updated to {to}"),
        Outcome::Nothing(why) => choice(why),
        Outcome::NotAllowed(Origin::Managed { instead }) => instead.to_owned(),
        Outcome::NotAllowed(_) => "automatic updates are off".to_owned(),
    })
}

fn choice(choice: Choice) -> String {
    match choice {
        Choice::Newest { pulled: false } => format!("{VERSION} is the newest"),
        Choice::Newest { pulled: true } => format!("{VERSION} was pulled; a newer one will come"),
        Choice::Take { version, .. } => format!("{version} is out"),
        Choice::NotYet { version, .. } => format!("{version} comes here later"),
        Choice::TooOld { newest } => format!("run the install script to get to {newest}"),
    }
}

fn data() -> PathBuf {
    let folder = env::var_os("XDG_DATA_HOME").map_or_else(
        || Path::new(&env::var_os("HOME").unwrap_or_default()).join(".local/share"),
        PathBuf::from,
    );
    folder.join("pacer")
}

fn keys() -> TrustedKeys {
    let Some(folder) = env::var_os("PACER_TEST_KEYS") else {
        return TrustedKeys::pacer();
    };
    let key = |name| fs::read(Path::new(&folder).join(name)).unwrap_or_default();
    TrustedKeys {
        ed25519: key("ed25519.pub").try_into().into_iter().collect(),
        ml_dsa_65: key("ml-dsa-65.pub").try_into().into_iter().collect(),
    }
}

struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> UtcMs {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        UtcMs(since.map_or(0, |since| since.as_millis() as i64))
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }
}
