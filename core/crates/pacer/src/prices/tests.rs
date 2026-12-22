//! Lists from a server that is not to be trusted with the one that is there.

use std::collections::VecDeque;

use pacer_domain::ModelId;
use pacer_domain::ProviderId;
use pacer_ports::{Deriver, Reply};
use serde_json::{Value, json};

use super::*;

/// The day after the newest date in the list this build carries. The dates
/// below were written as days after it: a fixed day fell behind the list
/// when the six-hourly price sync dated its catalog past it (2026-12-22).
fn first() -> i64 {
    let file = PriceFile::bundled();
    let newest = file.reviewed().max(file.checked()).expect("a dated list").0;
    newest.div_euclid(86_400_000) + 1
}

/// `days` after that day, as the list writes a date.
fn day(days: i64) -> String {
    Day(first() + days).to_string()
}

/// `days` after that day, at `hour`, as the list writes a moment.
fn moment(days: i64, hour: u8) -> String {
    format!("{}T{hour:02}:00:00Z", day(days))
}

/// Five days after it.
fn now() -> UtcMs {
    UtcMs((first() + 5) * 86_400_000)
}

/// Says these in turn, and then nothing.
struct Site(
    Mutex<VecDeque<Result<Reply, NetworkError>>>,
    Mutex<Vec<String>>,
);

impl Site {
    fn new(says: impl IntoIterator<Item = Result<Reply, NetworkError>>) -> Self {
        Self(Mutex::new(says.into_iter().collect()), Mutex::default())
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.1.lock().unwrap())
    }
}

impl Web for Site {
    fn ask(&self, question: &Question<'_>) -> Result<Reply, NetworkError> {
        assert!(question.token.is_none());
        self.1.lock().unwrap().push(question.url.to_owned());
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
        let name = format!("pacer-prices-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn text(&self) -> Option<String> {
        fs::read_to_string(self.0.join(FILE)).ok()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The list that this build carries, with `change`.
fn list(change: impl FnOnce(&mut Value)) -> String {
    let built_in = include_str!("../../../../../site/public/price-history.json");
    let mut list: Value = serde_json::from_str(built_in).unwrap();
    list["catalog"]["checkedAt"] = moment(4, 6).into();
    change(&mut list);
    list.to_string()
}

fn version(rules: &Rules, model: &str) -> u64 {
    rules.cost_version(&ProviderId::new("claude-code"), &ModelId::new(model))
}

#[test]
fn a_newer_list_takes_the_place_of_the_one_before_while_pacer_runs() {
    let folder = Folder::new();
    let (saved, rules) = Saved::read(&folder.0);
    let (old, other) = ("claude-fable-5-2", "claude-opus-5-5");
    let before = (version(&rules, old), version(&rules, other));
    assert!(before.0 != 0 && before.1 != 0);

    let new = list(|list| {
        let records = list["records"].as_array_mut().unwrap();
        let mut dearer = records[0].clone();
        assert_eq!(dearer["model"], old);
        dearer["effectiveFrom"] = day(0).into();
        dearer["perMTok"]["output"] = 44.into();
        records[0]["effectiveTo"] = day(0).into();
        records.push(dearer);
        list["asOf"] = day(3).into();
    });
    let site = Site::new([says(new.clone())]);
    assert_eq!(fetch(&site, &folder.0, now()), Fetched::New(None));
    assert_eq!(site.asked(), [ADDRESSES[0]]);
    assert_eq!(folder.text().as_ref(), Some(&new));

    // Who runs finds it, and only what that model used is counted anew.
    saved.look_again(&rules);
    assert_ne!(version(&rules, old), before.0);
    assert_eq!(version(&rules, other), before.1);
    assert_eq!(saved.checked(), Some(Day(now().0 / 86_400_000 - 1)));

    // The same one again is nothing new.
    let site = Site::new([says(new)]);
    assert_eq!(fetch(&site, &folder.0, now()), Fetched::Same);
}

#[test]
fn a_wrong_price_in_a_saved_list_is_put_right_by_a_later_one() {
    let folder = Folder::new();
    let with = |output: u32, checked: &str| {
        list(|list| {
            list["records"][0]["perMTok"]["output"] = output.into();
            list["asOf"] = checked.into();
        })
    };
    let (wrong, right) = (with(4, &day(3)), with(40, &day(4)));
    for (text, expected) in [
        (&wrong, Fetched::New(None)),
        (&right, Fetched::New(None)),
        (&wrong, Fetched::Same), // from a place that is behind
    ] {
        let site = Site::new([says(text.clone())]);
        assert_eq!(fetch(&site, &folder.0, now()), expected);
    }
    assert_eq!(folder.text(), Some(right));
}

#[test]
fn where_the_site_says_nothing_the_place_it_comes_from_is_asked() {
    let folder = Folder::new();
    let no = |status| {
        Ok(Reply {
            status,
            ..Reply::default()
        })
    };
    for first in [
        Err(NetworkError::TooSlow),
        no(429),
        no(304),
        says("<html>Sign in to the wireless network</html>"),
        says(b"\xff\xfe".to_vec()),
    ] {
        let site = Site::new([first, says(list(|_| {}))]);
        assert_eq!(fetch(&site, &folder.0, now()), Fetched::New(None));
        assert_eq!(site.asked(), ADDRESSES);
        fs::remove_file(folder.0.join(FILE)).unwrap();
    }
    // What is said is what the site did wrong.
    let site = Site::new([no(503), Err(NetworkError::Unreachable)]);
    let expected = Fetched::NoAnswer("HTTP 503".to_owned());
    assert_eq!(fetch(&site, &folder.0, now()), expected);
    assert_eq!(folder.text(), None);
}

/// None of these may cost anybody the prices they have.
#[test]
fn a_list_that_cannot_be_right_changes_nothing() {
    let folder = Folder::new();
    let good = list(|_| {});
    fs::write(folder.0.join(FILE), &good).unwrap();
    let newest = moment(5, 0);
    let each = |change: &dyn Fn(&mut Value)| {
        list(|list| {
            list["catalog"]["checkedAt"] = newest.as_str().into();
            for part in ["/records", "/catalog/records"] {
                let records = list.pointer_mut(part).unwrap().as_array_mut().unwrap();
                records.iter_mut().for_each(change);
            }
        })
    };
    let rate = |rate: Value| each(&move |record| record["perMTok"]["output"] = rate.clone());
    let not_one = "what the server sent is not a price file";
    let less = "what the server sent is without prices that were known before";
    let ahead =
        "what the server sent is dated in the future, or the clock of this computer is behind";
    let newer = "what the server sent is a price file for a newer version of Pacer";
    for (nth, (text, why)) in [
        (String::new(), not_one),
        ("{}".to_owned(), not_one),
        (good[..good.len() / 2].to_owned(), not_one),
        (good.replacen("\"input\":", "\"input\":NaN", 1), not_one),
        (list(|list| list["schema"] = 2.into()), newer),
        (list(|list| list["records"] = json!([])), less),
        (list(|list| list["catalog"] = Value::Null), less),
        (
            list(|list| drop(list["records"].as_array_mut().unwrap().remove(2))),
            less,
        ),
        (rate((-1).into()), less),
        (rate("NaN".into()), less),
        (rate("8".into()), less),
        (rate(1e300.into()), less),
        (rate(100_001.into()), less),
        (rate(Value::Null), less),
        (
            each(&|record| record["effectiveFrom"] = "soon".into()),
            less,
        ),
        (list(|list| list["asOf"] = day(40).into()), ahead),
        (
            list(|list| list["catalog"]["checkedAt"] = "9999-12-31T00:00:00Z".into()),
            ahead,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let site = Site::new([says(text)]);
        let expected = Fetched::NoAnswer(why.to_owned());
        assert_eq!(fetch(&site, &folder.0, now()), expected, "{nth}");
        assert_eq!(folder.text().as_ref(), Some(&good), "{nth}");
    }
    // Older ones are right, only of no use.
    for text in [
        list(|list| list["asOf"] = "2026-01-01".into()),
        list(|list| list["catalog"]["checkedAt"] = moment(3, 0).into()),
    ] {
        let site = Site::new([says(text)]);
        assert_eq!(fetch(&site, &folder.0, now()), Fetched::Same);
        assert_eq!(folder.text().as_ref(), Some(&good));
    }
}

#[test]
fn single_bad_entries_are_left_out_and_said() {
    let folder = Folder::new();
    let text = list(|list| {
        let records = list["records"].as_array_mut().unwrap();
        records.push(json!({ "model": "claude-saga-7", "effectiveFrom": day(4),
            "perMTok": { "input": -3 } }));
    });
    let site = Site::new([says(text)]);
    let expected = "1 entries of the new price list could not be read and are left out.";
    assert_eq!(
        fetch(&site, &folder.0, now()),
        Fetched::New(Some(expected.to_owned()))
    );
}

#[test]
fn a_saved_list_that_nobody_can_read_is_replaced_by_any() {
    let folder = Folder::new();
    fs::write(folder.0.join(FILE), "{").unwrap();
    let (saved, rules) = Saved::read(&folder.0);
    assert_eq!(saved.broken(), Some(PriceFileError::NotAPriceFile));
    let built_in = include_str!("../../../../../site/public/price-history.json");
    let site = Site::new([says(built_in)]);
    assert_eq!(fetch(&site, &folder.0, now()), Fetched::New(None));
    saved.look_again(&rules);
    assert_eq!(saved.broken(), None);
}

#[test]
fn a_folder_that_takes_nothing_is_said() {
    let site = Site::new([says(list(|_| {}))]);
    let nowhere = Path::new("/nonexistent/pacer");
    let expected = Fetched::NotSaved(std::io::ErrorKind::NotFound);
    assert_eq!(fetch(&site, nowhere, now()), expected);
}
