//! Whether Pacer's folder is one that only its owner can change. Setup puts into it what
//! Claude Code is then told to run (the plugins), so whoever else could change it would
//! have their code run as the person.

use pacer_platform_native::files::{Unsafe, unsafe_for_own};

use super::Here;
use crate::Failure;

/// What is wrong with the folder, said for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doubt {
    pub why: String,
    /// What to type if the person may change it.
    pub run: Option<String>,
}

impl Doubt {
    const INSTEAD: &str = "set PACER_DATA_DIR to a folder of your own";

    /// One line for whoever has to act.
    fn line(&self) -> String {
        match &self.run {
            Some(run) => format!("{} Type `{run}`, or {}.", self.why, Self::INSTEAD),
            None => format!("{} Set PACER_DATA_DIR to a folder of your own.", self.why),
        }
    }

    /// For a check that has the command on a line of its own.
    pub fn instead(&self) -> String {
        match self.run {
            Some(_) => format!(
                "{} Set PACER_DATA_DIR to a folder of your own, or:",
                self.why
            ),
            None => format!("{} Set PACER_DATA_DIR to a folder of your own.", self.why),
        }
    }
}

pub fn doubt(here: &Here) -> Option<Doubt> {
    let data = here.short(&here.data);
    Some(match unsafe_for_own(&here.data)? {
        Unsafe::OtherOwner => Doubt {
            why: format!(
                "{data} belongs to another user, who could change what Claude Code is told to \
                 run from it."
            ),
            run: None,
        },
        Unsafe::OthersMayWrite => Doubt {
            why: format!(
                "Others on this computer may write in {data}, so they could change what Claude \
                 Code is told to run from it."
            ),
            run: Some(format!("chmod 700 {data}")),
        },
        Unsafe::SwapAbove(above) => Doubt {
            why: format!(
                "Others can change {}, and so take {data} away and put their own there.",
                here.short(&above)
            ),
            run: None,
        },
    })
}

/// Refuses a folder that is not the person's own, before anything is put in it.
pub fn check(here: &Here) -> Result<(), Failure> {
    doubt(here).map_or(Ok(()), |doubt| Err(Failure::no_answer(doubt.line())))
}
