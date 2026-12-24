//! Tests of the whole store. Those of one part are beside it.

mod agreement;
mod dice;
mod files;
mod processes;
mod reach;
mod reads;
mod real;

use std::cell::RefCell;

use crate::SqliteStore;
use crate::testing::Folder;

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
