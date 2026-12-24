//! The recorded cases of the Mac app's `pacer` again, this time with the program as
//! people start it: its store, its files, and a clock that a test gives it.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "../common/mod.rs"]
mod common;
mod compare;
mod left_out;
mod said_otherwise;
mod world;

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Map, Value};

#[test]
fn recorded_cases_come_out_the_same_from_a_store() {
    let cases = Mutex::new(VecDeque::from(cases()));
    let found = Mutex::new((0, vec![]));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let next = cases.lock().unwrap().pop_front();
                    let Some(case) = next else { return };
                    let differences = world::World::new(&case).run(&case);
                    let mut found = found.lock().unwrap();
                    found.0 += 1;
                    found.1.extend(differences);
                }
            });
        }
    });
    let (ran, mut wrong) = found.into_inner().unwrap();
    wrong.sort();
    println!("{ran} cases");
    assert!(ran > 150 || std::env::var_os("PACER_GATE_CASE").is_some());
    let number = wrong.len();
    assert!(wrong.is_empty(), "{number} in {ran}\n{}", wrong.join("\n"));
}

/// Beside a daemon each look is one question to it, and the command opens no store. Every
/// case comes out as it was recorded, and all that came of each step is the same as from the
/// store, to the byte: what was printed, the exit code, how long it took, and the files.
#[test]
fn recorded_cases_come_out_the_same_from_a_daemon_as_from_a_store() {
    let cases = Mutex::new(VecDeque::from(cases()));
    let found = Mutex::new((0, 0, vec![]));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let next = cases.lock().unwrap().pop_front();
                    let Some(case) = next else { return };
                    let name = case["name"].as_str().unwrap();
                    let (_, from_store, _) = world::World::new(&case).run_and_tell(&case);
                    let (mut wrong, from_daemon, looks) =
                        world::World::beside_a_daemon(&case).run_and_tell(&case);
                    for (nth, (store, daemon)) in from_store.iter().zip(&from_daemon).enumerate() {
                        if store != daemon {
                            let (store, daemon) = (Value::from(store.clone()), Value::from(daemon.clone()));
                            wrong.push(format!(
                                "{name}, step {nth}: from the store {store}\n  from the daemon {daemon}"
                            ));
                        }
                    }
                    let mut found = found.lock().unwrap();
                    found.0 += 1;
                    found.1 += looks;
                    found.2.extend(wrong);
                }
            });
        }
    });
    let (ran, looks, mut wrong) = found.into_inner().unwrap();
    wrong.sort();
    println!("{ran} cases, {looks} looks answered by a daemon");
    assert!(ran > 150 || std::env::var_os("PACER_GATE_CASE").is_some());
    // The daemon was the one that answered.
    assert!(looks >= ran, "{looks} looks in {ran} cases");
    let number = wrong.len();
    assert!(wrong.is_empty(), "{number} in {ran}\n{}", wrong.join("\n"));
}

/// `PACER_GATE_CASES` names another folder with some, and
/// `PACER_GATE_CASE` a part of the names of the ones to run.
fn cases() -> Vec<Value> {
    let here = || concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/gate").into();
    let folder = std::env::var_os("PACER_GATE_CASES").map_or_else(here, PathBuf::from);
    let only = std::env::var("PACER_GATE_CASE").unwrap_or_default();
    let mut cases = vec![];
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "json") || path.ends_with("burn.json") {
            continue;
        }
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        cases.extend(list(&file["vectors"]));
    }
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    cases.retain_mut(|case| {
        let is_left_out = left_out::why(case);
        let why = is_left_out.or_else(|| left_out::cut(case));
        if let Some(why) = why {
            *reasons.entry(why).or_default() += 1;
        }
        let is_empty = list(&case["steps"]).is_empty();
        let is_it = case["name"].as_str().unwrap().contains(&only);
        is_left_out.is_none() && !is_empty && is_it
    });
    println!("left out, or only as far as that: {reasons:#?}");
    cases
}

pub fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

pub fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

pub fn texts(value: &Value) -> Vec<String> {
    let texts = list(value).into_iter();
    texts
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}
