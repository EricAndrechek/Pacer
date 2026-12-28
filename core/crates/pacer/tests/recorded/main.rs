//! The recorded cases of the Mac app's `pacer` again, this time with the program as
//! people start it: its store, its files, and a clock that a test gives it.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "../common/mod.rs"]
mod common;
mod compare;
mod left_out;
mod said_otherwise;
mod world;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{Map, Value};

/// What came of one case: its name, what is different from the record, and all that came of
/// each step.
type Came = (String, Vec<String>, Vec<Map<String, Value>>);

/// What came of each case from the store, in the order of [`cases`]. Worked out once, for
/// both tests here: from a daemon each case comes out the same as this.
fn from_the_store() -> &'static [Came] {
    static FROM_THE_STORE: OnceLock<Vec<Came>> = OnceLock::new();
    FROM_THE_STORE.get_or_init(|| {
        let all = cases();
        each_case(&all, |case| {
            let name = case["name"].as_str().unwrap().to_owned();
            let (wrong, came, _) = world::World::new(case).run_and_tell(case);
            (name, wrong, came)
        })
    })
}

/// `run` for each of `cases`, four at a time, in their order.
fn each_case<T: Send>(cases: &[Value], run: impl Fn(&Value) -> T + Sync) -> Vec<T> {
    let next = Mutex::new(cases.iter().enumerate());
    let done = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some((nth, case)) = next.lock().unwrap().next() else {
                        return;
                    };
                    let came = run(case);
                    done.lock().unwrap().push((nth, came));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(nth, _)| *nth);
    done.into_iter().map(|(_, came)| came).collect()
}

#[test]
fn recorded_cases_come_out_the_same_from_a_store() {
    let found = from_the_store();
    let mut wrong: Vec<_> = found
        .iter()
        .flat_map(|(_, wrong, _)| wrong.clone())
        .collect();
    wrong.sort();
    let ran = found.len();
    println!("{ran} cases");
    assert!(ran > 150 || std::env::var_os("PACER_GATE_CASE").is_some());
    let number = wrong.len();
    assert!(wrong.is_empty(), "{number} in {ran}\n{}", wrong.join("\n"));
}

/// Beside a daemon each look is one question to it, and the command opens no store. Every
/// case comes out as it was recorded, and all that came of each step is the same as from the
/// store, to the byte: what was printed, the exit code, how long it took, and the files.
///
/// Not without the feature `online`: what a daemon answers a look with is not of it, and the
/// cases are run from the store all the same.
#[test]
#[cfg_attr(
    not(feature = "online"),
    ignore = "a look is the same without `online`, and the store is run in this pass too"
)]
fn recorded_cases_come_out_the_same_from_a_daemon_as_from_a_store() {
    let cases = cases();
    let from_the_store = from_the_store();
    assert_eq!(cases.len(), from_the_store.len());
    let found = each_case(&cases, |case| {
        world::World::beside_a_daemon(case).run_and_tell(case)
    });
    let (mut ran, mut looks, mut wrong) = (0, 0, vec![]);
    let both = from_the_store.iter().zip(found);
    for ((name, _, from_store), (differences, from_daemon, asked)) in both {
        wrong.extend(differences);
        for (nth, (store, daemon)) in from_store.iter().zip(&from_daemon).enumerate() {
            if store != daemon {
                let (store, daemon) = (Value::from(store.clone()), Value::from(daemon.clone()));
                wrong.push(format!(
                    "{name}, step {nth}: from the store {store}\n  from the daemon {daemon}"
                ));
            }
        }
        ran += 1;
        looks += asked;
    }
    wrong.sort();
    println!("{ran} cases, {looks} looks answered by a daemon");
    assert!(ran > 150 || std::env::var_os("PACER_GATE_CASE").is_some());
    // The daemon was the one that answered.
    assert!(looks >= ran, "{looks} looks in {ran} cases");
    let number = wrong.len();
    assert!(wrong.is_empty(), "{number} in {ran}\n{}", wrong.join("\n"));
}

/// Through the small program that agents start for a gate and a status (`pacer-gate`), beside
/// the daemon: it hands on each gate and status, which the daemon runs, and has the whole
/// program run the rest. All that came of each step is the same as from the store, to the
/// byte, as beside a daemon: what was printed, the exit code, how long it took, and the files.
#[test]
#[cfg_attr(
    not(feature = "online"),
    ignore = "a look is the same without `online`, and the store is run in this pass too"
)]
fn recorded_cases_come_out_the_same_through_the_small_program() {
    let cases = cases();
    let from_the_store = from_the_store();
    assert_eq!(cases.len(), from_the_store.len());
    let found = each_case(&cases, |case| {
        world::World::through_the_small_program(case).run_and_tell_all(case)
    });
    let (mut ran, mut handed, mut whole, mut wrong) = (0, 0, 0, vec![]);
    let both = from_the_store.iter().zip(found);
    for ((name, _, from_store), (differences, through, _, told)) in both {
        wrong.extend(differences);
        for (nth, (store, small)) in from_store.iter().zip(&through).enumerate() {
            if store != small {
                let (store, small) = (Value::from(store.clone()), Value::from(small.clone()));
                wrong.push(format!(
                    "{name}, step {nth}: from the store {store}\n  through the small program {small}"
                ));
            }
        }
        for (nth, (word, said)) in told.iter().enumerate() {
            let is_handed_on = ["gate", "status"].contains(&word.as_str());
            match said.as_str() {
                "ran" if is_handed_on => handed += 1,
                // Words that only the whole program knows, which it says are wrong.
                "whole: not a command that is handed on" => whole += 1,
                // Whose limits another folder of Claude's has, the daemon does not read.
                // And it writes no verdict in a file that is not named as one.
                "whole: the daemon does not run it"
                    if [world::ANOTHER_FOLDER, world::ANOTHER_NAME]
                        .iter()
                        .any(|why| word.ends_with(why)) =>
                {
                    whole += 1;
                }
                _ => wrong.push(format!("{name}, step {nth}: {word}, {said}")),
            }
        }
        ran += 1;
    }
    wrong.sort();
    println!("{ran} cases: {handed} steps run by the daemon, {whole} by the whole program");
    assert!(ran > 150 || std::env::var_os("PACER_GATE_CASE").is_some());
    assert!(
        handed >= ran,
        "{handed} steps run by the daemon in {ran} cases"
    );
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
