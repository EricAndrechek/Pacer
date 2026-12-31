//! Tests of the whole store. Those of one part are beside it.

mod again;
mod agreement;
mod dice;
mod files;
mod processes;
mod reach;
mod reads;
mod real;

use std::cell::RefCell;

use pacer_ports::{ChangeSet, Reached, StoreResult};

use crate::SqliteStore;
use crate::testing::Folder;

/// What this store and the memory store told of the same batches is the same, but for how far
/// back a change reaches: the memory store is only careful there (a link reaches everything),
/// and may say earlier than this store, never later.
fn told_alike(mine: &[StoreResult<ChangeSet>], right: &[StoreResult<ChangeSet>]) {
    let covers = |careful: Option<pacer_domain::UtcMs>, exact: Option<pacer_domain::UtcMs>| {
        exact.is_none_or(|exact| careful.is_some_and(|careful| careful <= exact))
    };
    for (mine, right) in mine.iter().zip(right) {
        if let (Ok(mine), Ok(right)) = (mine, right) {
            let (exact, careful) = (mine.reach, right.reach);
            let is_covered = covers(careful.stored, exact.stored)
                && covers(careful.moved, exact.moved)
                && covers(careful.reread, exact.reread);
            assert!(is_covered, "{mine:?} reaches further than {right:?}");
        }
    }
    let plain = |told: &[StoreResult<ChangeSet>]| -> Vec<StoreResult<ChangeSet>> {
        let without = |changes: &ChangeSet| ChangeSet {
            reach: Reached::default(),
            ..changes.clone()
        };
        told.iter()
            .map(|it| it.as_ref().map(without).map_err(Clone::clone))
            .collect()
    };
    assert_eq!(plain(mine), plain(right));
}

#[test]
fn keeps_the_rules_of_a_store() {
    let folders = RefCell::new(Vec::new());
    pacer_ports::testing::conformance::check(&|| {
        let folder = Folder::new();
        let store = SqliteStore::open(folder.path()).unwrap();
        folders.borrow_mut().push(folder);
        Box::new(store)
    });
}
