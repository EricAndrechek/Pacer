//! Whether everything that should be here is, from the old file itself. Sums are made by
//! SQLite from its columns and not with the code that made the facts, or a mistake there
//! would agree with itself.

mod cost;
mod days;
mod readings;
mod requests;
mod sessions;
mod several;
mod whose;

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{AccountLink, AccountLinks, FolderObservation, Zone};
use pacer_ports::{Deriver, Store};

use crate::corrected::corrections;
use crate::error::Result;
use crate::folders::folders;
use crate::logins::Links;
use crate::old::OldStore;
use crate::readings::paid_alone;
use crate::requests::Transcripts;
use crate::set_up::{self, TokenPlace};

use days::Days;
use readings::Readings;

pub use cost::Cost;
pub use requests::Requests;
pub use whose::{Landed, Whose};

/// Things of the old file that have to be here, one for one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub there: u64,
    pub missing: u64,
    /// Here, and saying something else.
    pub wrong: u64,
}

impl Held {
    fn holds(&self) -> bool {
        self.missing == 0 && self.wrong == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Check {
    pub requests: Requests,
    /// One for each minute of each limit from each source.
    pub readings: Held,
    /// How many limits those are of, counted once for each source.
    pub limits: usize,
    /// Rows of limits that have no name or no share.
    pub unnamed: u64,
    /// Amounts paid beyond the plan that the app wrote down with no limit, and that are not here.
    pub paid_alone: u64,
    pub links: Held,
    pub folders: Held,
    pub cost: Cost,
    pub whose: Whose,
    pub settings: Held,
    /// For each project of the app's, in how many requests it is now which project.
    pub projects: BTreeMap<String, BTreeMap<Landed, u64>>,
}

impl Check {
    /// Whether nothing is missing or wrong. What is worked out from the facts (cost, whose
    /// it was, the project) is only told: it can be worked out better at any time.
    pub fn holds(&self) -> bool {
        self.is_sound() && self.requests.holds()
    }

    /// Whether nothing is wrong, though some rows may be left for a later import.
    pub fn is_sound(&self) -> bool {
        let held = [self.readings, self.links, self.folders, self.settings];
        self.requests.is_sound() && held.iter().all(Held::holds)
    }
}

/// `zone` is the one whose days the app counted in. `store` must have its totals by `rules`.
/// `read` is what there was when its rows were taken in. `how_far` is told now and then, from 0 to
/// 1, by how long each part takes for a long history.
pub fn check(
    old: &OldStore,
    store: &dyn Store,
    rules: &dyn Deriver,
    zone: &Zone,
    token: &dyn TokenPlace,
    read: Transcripts,
    how_far: &mut dyn FnMut(f64),
) -> Result<Check> {
    let before = Days::here(store)?;
    let here = store.account_links()?.value;
    let links = links(old, store, &here)?;
    let owners = AccountLinks::new(here);
    let (whose, projects) = whose::check(old, store, rules, &owners)?;
    how_far(0.07);
    let mut readings = Readings::read(old, &owners, store.id())?;
    let requests = {
        let mut how_far = |share| how_far(0.13 + 0.83 * share);
        let here = (store, &owners, &before);
        requests::check(old, here, read, &mut readings, &mut how_far)?
    };
    Ok(Check {
        requests,
        readings: readings.held(),
        limits: readings.limits(),
        unnamed: readings.unnamed,
        paid_alone: paid_alone(old)?,
        links,
        folders: looks(old, store)?,
        cost: cost::check(old, store, zone)?,
        whose,
        settings: set_up::check(old, store, rules, token)?,
        projects,
    })
}

fn links(old: &OldStore, store: &dyn Store, here: &[AccountLink]) -> Result<Held> {
    let there = Links::read(old, store.id())?;
    let unfounded = sessions::unfounded(old, here, &there.sessions, store.id())?;
    let taken_back = corrections(here, &there, store.id()).len() as u64;
    let key = |link: &AccountLink| (link.session.clone(), link.login.clone(), link.at);
    let here: BTreeMap<_, _> = here
        .iter()
        .filter(|link| link.writer == *store.id())
        .map(|link| (key(link), &link.account))
        .collect();
    let mut held = Held {
        wrong: unfounded + taken_back,
        ..Held::default()
    };
    for link in there.login.iter().chain(&there.sessions) {
        held.there += 1;
        match here.get(&key(link)) {
            None => held.missing += 1,
            // Better evidence may name somebody else, or somebody where nobody was known.
            Some(None) if link.account.is_some() => held.wrong += 1,
            Some(_) => {}
        }
    }
    Ok(held)
}

fn looks(old: &OldStore, store: &dyn Store) -> Result<Held> {
    let there = folders(old, store.id())?.looks;
    let name = |look: &FolderObservation| (look.folder.clone(), look.at);
    let address = |look: &FolderObservation| {
        let remotes = look.repository.iter().flat_map(|it| &it.remotes);
        remotes
            .map(|remote| remote.address.clone())
            .collect::<BTreeSet<_>>()
    };
    let folders = store.folders()?.value;
    let here = folders.iter().filter(|it| it.writer == *store.id());
    let here = here.flat_map(|folder| &folder.looks);
    let here: BTreeMap<_, _> = here.map(|look| (name(look), address(look))).collect();
    let mut held = Held::default();
    for look in &there {
        held.there += 1;
        match here.get(&name(look)) {
            None => held.missing += 1,
            Some(found) if *found != address(look) => held.wrong += 1,
            Some(_) => {}
        }
    }
    Ok(held)
}
