//! Whether the work that waits for spare capacity can ever run (`spare.folders` of
//! `core/docs/settings.md`): a program that switches this computer's login has to say whether
//! there is some, and where none does that work waits for good, which nobody sees otherwise.

use std::path::Path;

use pacer_domain::UtcMs;
use pacer_domain::settings::at_home;
use pacer_engine::limits::Owners;
use pacer_ports::{Store, Views};

use super::Check;
use crate::gate::{heartbeat, spare_folders};
use crate::open::Pacer;
use crate::setup::Here;

const ABOUT: &str = "spare";

/// Nothing where nobody named a folder, as for nearly everybody.
pub fn look(here: &Here, pacer: &Pacer, now: UtcMs, checks: &mut Vec<Check>) {
    let folders = match spare_folders(pacer.store.as_ref(), &pacer.agents[0].id, None) {
        Ok(named) => named.folders,
        Err(error) => {
            checks.push(Check::unknown(
                ABOUT,
                format!("Which folders wait for spare capacity cannot be read: {error}."),
            ));
            return;
        }
    };
    if folders.is_empty() {
        return;
    }
    let many = match folders.len() {
        1 => "1 folder".to_owned(),
        many => format!("{many} folders"),
    };
    let what =
        format!("Work in {many} waits for spare capacity on another login (`spare.folders`).");
    let login = pacer.store.account_links().ok().and_then(|links| {
        let owners = Owners::of_logins(&links.value, &[], &pacer.agents[0].id, now);
        Some(owners.default_login(pacer.store.id())?.account)
    });
    checks.push(said(&what, here, login.as_deref(), now));
    let home = here.places.home.display().to_string();
    for folder in &folders {
        let folder = at_home(folder, &home);
        if !Path::new(&folder).is_dir() {
            checks.push(Check::note(
                ABOUT,
                format!(
                    "`spare.folders` names {}, which is not there now.",
                    here.short(Path::new(&folder))
                ),
            ));
        }
    }
}

/// What the switcher says of it. `login` is the one that this computer uses.
fn said(what: &str, here: &Here, login: Option<&str>, now: UtcMs) -> Check {
    let (path, beat) = heartbeat(now);
    let never = |why: &str| {
        let text = format!(
            "{what} None of it runs: {why} {}. Until one says that there is some, it runs only \
             if you take the setting back.",
            here.short(&path)
        );
        Check::todo(ABOUT, text).run("pacer config unset spare.folders")
    };
    let Some(beat) = beat else {
        return never("no program that switches logins wrote lately to");
    };
    match beat.spare {
        None => never("the program that switches logins does not say whether there is any, in"),
        Some(false) => Check::ok(ABOUT, format!("{what} There is none now, so it waits.")),
        Some(true) if beat.has_spare(now, login) => {
            Check::ok(ABOUT, format!("{what} There is some now."))
        }
        Some(true) if login.is_none() => Check::note(
            ABOUT,
            format!("{what} It waits, as Pacer does not know which login this computer uses."),
        ),
        Some(true) => Check::note(
            ABOUT,
            format!(
                "{what} It waits, as the program that switches logins speaks of another login \
                 than the one that Pacer finds this computer on."
            ),
        ),
    }
}
