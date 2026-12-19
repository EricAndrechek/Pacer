//! Whether Pacer's folder is one that only its owner can change. Setup puts into it what
//! Claude Code is then told to run (the plugins), so whoever else could change it would
//! have their code run as the person. And whether the daemon can answer there.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::SocketAddr;
use std::path::Path;

use pacer_api::SOCKET;
use pacer_platform_native::files::{Unsafe, unsafe_for_own, user};

use super::Here;
use crate::Failure;

/// What is wrong with the folder, said for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doubt {
    pub why: String,
    /// What to type if the person may change it.
    pub run: Option<String>,
    /// The folder that would do.
    other: &'static str,
}

const OWN: &str = "a folder of your own";

impl Doubt {
    /// One line for whoever has to act.
    fn line(&self) -> String {
        let Self { why, run, other } = self;
        match run {
            Some(run) => format!("{why} Type `{run}`, or set PACER_DATA_DIR to {other}."),
            None => format!("{why} Set PACER_DATA_DIR to {other}."),
        }
    }

    /// For a check that has the command on a line of its own.
    pub fn instead(&self) -> String {
        let Self { why, run, other } = self;
        let end = if run.is_some() { ", or:" } else { "." };
        format!("{why} Set PACER_DATA_DIR to {other}{end}")
    }
}

pub fn doubt(here: &Here) -> Option<Doubt> {
    is_unsafe(here).or_else(|| is_too_long(here))
}

/// A socket's whole path has a little over a hundred letters, as systems have it. In a longer
/// one no daemon can answer, and systemd would start it again and again.
fn is_too_long(here: &Here) -> Option<Doubt> {
    let socket = here.data.join(SOCKET);
    SocketAddr::from_pathname(&socket).is_err().then(|| Doubt {
        why: format!(
            "{} is too long a path for the socket that Pacer's background service answers at.",
            here.short(&socket)
        ),
        run: None,
        other: "a folder with a shorter one",
    })
}

fn is_unsafe(here: &Here) -> Option<Doubt> {
    let data = here.short(&here.data);
    Some(match unsafe_for_own(&here.data)? {
        Unsafe::OtherOwner => Doubt {
            other: OWN,
            why: format!(
                "{data} belongs to another user, who could change what Claude Code is told to \
                 run from it."
            ),
            run: None,
        },
        Unsafe::OthersMayWrite => Doubt {
            other: OWN,
            why: format!(
                "Others on this computer may write in {data}, so they could change what Claude \
                 Code is told to run from it."
            ),
            run: Some(format!("chmod 700 {data}")),
        },
        Unsafe::SwapAbove(above) => Doubt {
            other: OWN,
            why: format!(
                "Others can change {}, and so take {data} away and put their own there.",
                here.short(&above)
            ),
            // Often the home folder itself, as some virtual machines are made.
            run: is_own(&above).then(|| format!("chmod go-w {}", here.short(&above))),
        },
    })
}

fn is_own(folder: &Path) -> bool {
    fs::metadata(folder).is_ok_and(|found| found.uid() == user())
}

/// Refuses a folder that will not do, before anything is put in it.
pub fn check(here: &Here) -> Result<(), Failure> {
    doubt(here).map_or(Ok(()), |doubt| Err(Failure::no_answer(doubt.line())))
}
