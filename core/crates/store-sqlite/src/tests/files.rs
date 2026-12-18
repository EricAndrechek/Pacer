//! The file itself: making it, opening it, and what is wrong with one.

use std::sync::Barrier;

use crate::SqliteStore;
use crate::testing::Folder;
use pacer_ports::Store;

/// Found with eight commands started at once on a new folder: one in a hundred read
/// half of a store that another was making, and took it for someone else's database.
#[test]
fn many_can_open_a_new_store_at_once() {
    const OPENERS: usize = 8;
    for _ in 0..60 {
        let folder = Folder::new();
        let start = Barrier::new(OPENERS);
        let ids: Vec<_> = std::thread::scope(|threads| {
            let openers: Vec<_> = (0..OPENERS)
                .map(|_| {
                    threads.spawn(|| {
                        start.wait();
                        SqliteStore::open(folder.path()).map(|store| store.id().clone())
                    })
                })
                .collect();
            openers
                .into_iter()
                .map(|opener| opener.join().unwrap())
                .collect()
        });
        let first = ids[0].clone().unwrap();
        for id in ids {
            assert_eq!(id, Ok(first.clone()));
        }
    }
}
