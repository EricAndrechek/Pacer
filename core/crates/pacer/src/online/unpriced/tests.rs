//! A model without a price is told only after a list fetched since its first request still
//! lacks it. Nothing here sends: what would be told is collected.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use pacer_domain::{Day, RequestId};
use pacer_engine::Rules;
use pacer_ports::testing::{ManualClock, MemoryStore, request};
use pacer_ports::{Batch, NetworkError, Question, Reply, WriterRole};
use serde_json::Value;

use super::*;

const DAY: i64 = 86_400_000;
const HOUR: i64 = 60 * 60 * 1000;
const NEW: &str = "claude-opus-9-9";

/// Says these in turn, and then nothing.
struct Site(Mutex<VecDeque<Result<Reply, NetworkError>>>);

impl Site {
    fn new(says: impl IntoIterator<Item = Result<Reply, NetworkError>>) -> Self {
        Self(Mutex::new(says.into_iter().collect()))
    }
}

impl Web for Site {
    fn ask(&self, _: &Question<'_>) -> Result<Reply, NetworkError> {
        let says = self.0.lock().unwrap().pop_front();
        says.unwrap_or(Err(NetworkError::Unreachable))
    }
}

fn says(body: impl Into<Vec<u8>>) -> Result<Reply, NetworkError> {
    Ok(Reply {
        status: 200,
        headers: vec![],
        body: body.into(),
    })
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("pacer-unpriced-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn built_in() -> Value {
    let text = include_str!("../../../../../../site/public/price-history.json");
    serde_json::from_str(text).unwrap()
}

/// Five days after the newest date in the list this build carries.
fn now() -> UtcMs {
    let file = PriceFile::bundled();
    let newest = file.reviewed().max(file.checked()).unwrap().0;
    UtcMs((newest.div_euclid(DAY) + 6) * DAY)
}

/// A newer list than the one this build carries, with a price for `NEW` if it says so.
fn list(prices_new: bool) -> String {
    let mut list = built_in();
    let day = |days: i64| Day(now().0 / DAY - 5 + days).to_string();
    list["catalog"]["checkedAt"] = format!("{}T06:00:00Z", day(4)).into();
    list["asOf"] = day(3).into();
    if prices_new {
        let records = list["records"].as_array_mut().unwrap();
        let mut record = records[0].clone();
        record["model"] = NEW.into();
        record["effectiveFrom"] = day(0).into();
        records.push(record);
    }
    list.to_string()
}

use pacer_domain::price::PriceFile;

struct Place {
    folder: Folder,
    store: MemoryStore,
    clock: ManualClock,
    told: Mutex<BTreeSet<ClaudeModel>>,
    said: Mutex<Vec<String>>,
    next: Mutex<u32>,
}

impl Place {
    fn new() -> Self {
        Self {
            folder: Folder::new(),
            store: MemoryStore::default(),
            clock: ManualClock::at(now()),
            told: Mutex::default(),
            said: Mutex::default(),
            next: Mutex::default(),
        }
    }

    /// A request of `model`, `ms` after now, priced as this build would.
    fn uses(&self, model: &str, ms: i64) {
        let mut next = self.next.lock().unwrap();
        *next += 1;
        let mut request = request(now().0 + ms, RequestId::new(format!("r{next}"), None), 10);
        request.model = Some(ModelId::new(model));
        let batch = Batch {
            facts: vec![request.into()],
            ..Batch::default()
        };
        let rules = Rules::new(&price_list(None).0);
        let mut ledger = self.store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &rules).unwrap();
    }

    /// What was told by one fetch.
    fn fetch(&self, answer: Result<Reply, NetworkError>) -> Vec<String> {
        let site = Site::new([answer]);
        fetch_and_tell(
            &site,
            &self.store,
            &self.folder.0,
            &self.clock,
            &self.told,
            |model| {
                self.said.lock().unwrap().push(model.text().to_owned());
            },
        );
        std::mem::take(&mut self.said.lock().unwrap())
    }
}

#[test]
fn a_model_that_nothing_prices_is_told_by_the_fetch_that_comes_after_its_request() {
    let place = Place::new();
    place.uses(NEW, -3 * HOUR);
    // Nothing is told while no fetch has been made: the list may be a day old.
    assert!(place.said.lock().unwrap().is_empty());
    // And not by one that failed.
    assert_eq!(place.fetch(Err(NetworkError::Unreachable)), [] as [&str; 0]);
    assert_eq!(place.fetch(says("<html>Sign in</html>")), [] as [&str; 0]);
    // A list as it was, a newer one that lacks it too: told.
    assert_eq!(place.fetch(says(list(false))), [NEW]);
    // The second fetch, and a second request, tell nothing more in this run.
    place.uses(NEW, -2 * HOUR);
    assert!(place.fetch(says(list(false))).is_empty());
}

#[test]
fn the_same_list_again_after_the_request_tells_it_too() {
    let place = Place::new();
    place.fetch(says(list(false)));
    // The list as it is saved is the one that a server answers with: nothing new in it.
    place.told.lock().unwrap().clear();
    place.uses(NEW, -HOUR);
    assert_eq!(place.fetch(says(list(false))), [NEW]);
}

#[test]
fn a_model_that_the_fresh_list_prices_is_never_told() {
    let place = Place::new();
    place.uses(NEW, -3 * HOUR);
    assert!(place.fetch(says(list(true))).is_empty());
    assert!(place.fetch(says(list(true))).is_empty());
}

#[test]
fn a_request_after_the_fetch_began_waits_for_the_next_fetch() {
    let place = Place::new();
    // Made while the list was being fetched, or after: the list may be older than it.
    place.uses(NEW, 10 * 60 * 1000);
    assert!(place.fetch(says(list(false))).is_empty());
    place.clock.sleep(Duration::from_secs(3600));
    assert_eq!(place.fetch(says(list(false))), [NEW]);
}

#[test]
fn a_run_that_was_started_again_says_it_again_to_the_one_who_keeps_what_was_told() {
    let place = Place::new();
    place.uses(NEW, -HOUR);
    assert_eq!(place.fetch(says(list(false))), [NEW]);
    place.told.lock().unwrap().clear();
    assert_eq!(place.fetch(says(list(false))), [NEW]);
}

#[test]
fn only_a_versioned_claude_id_is_ever_named() {
    let place = Place::new();
    for model in [
        "<synthetic>",
        "claude-sonnet-acme-prod",
        "acme-private-model-7",
        "acme/claude-opus-9-9",
    ] {
        place.uses(model, -HOUR);
    }
    assert!(place.fetch(says(list(false))).is_empty());
    // One by a date, a long context or a cloud's name is the one model.
    place.uses("claude-opus-9-9-20261221", -HOUR);
    place.uses("claude-opus-9-9[1m]", -HOUR);
    assert_eq!(place.fetch(says(list(false))), [NEW]);
}

#[test]
fn what_nobody_used_of_late_is_not_asked_about() {
    let place = Place::new();
    place.uses(NEW, -3 * DAY);
    assert!(place.fetch(says(list(false))).is_empty());
}
