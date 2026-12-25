use std::fs;
use std::sync::{Arc, Mutex};

use pacer_domain::settings::SettingName;
use pacer_domain::{Extras, StoreFile, UtcMs, WriterId};
use pacer_ports::Store;
use pacer_ports::testing::MemoryStore;
use serde_json::json;

use super::{HERE, Place, reset, store};
use crate::settings_file::{Keeping, problems};
#[cfg(feature = "online")]
use crate::settings_file::{Told, switch_changed, turning_off};

/// The copy of the switches beside the store, which is what the daemon's sender reads.
#[cfg(feature = "online")]
fn copy(place: &Place) -> String {
    fs::read_to_string(place.here().data.join("reports/switches.json")).unwrap_or_default()
}

#[cfg(feature = "online")]
fn copy_is(place: &Place, crashes: bool, usage: bool) {
    let expected = format!(r#"{{"crashes":{crashes},"usage":{usage}}}"#);
    assert_eq!(copy(place), expected);
}

/// The look of the daemon's thread for the file, and what its API turns the copy with.
#[cfg(feature = "online")]
fn shared(place: &Place) -> (Keeping, Told) {
    let told = Told::default();
    (place.keeping().sharing(told.clone()), told)
}

/// What the daemon does when a switch is changed at its API. `stores`: whether the store takes
/// the change, which one that is busy for longer than the daemon waits does not.
#[cfg(feature = "online")]
fn at_the_api(
    place: &Place,
    told: &Told,
    name: SettingName,
    value: serde_json::Value,
    stores: bool,
) {
    if value == json!(false) {
        turning_off(&place.here(), &name);
    }
    if stores {
        place.set(name.clone(), Some(value));
        switch_changed(&place.here(), place.store.as_ref(), told, &name);
    }
}

/// As `chezmoi apply --force`, a `git checkout` in a Stow repository, or a `cp` of another
/// computer's file do: another file at the same place, which lacks lines. It changes nothing,
/// a "no" least of all, and what it lacks is written there again.
#[cfg(feature = "online")]
#[test]
fn a_file_put_in_its_place_without_a_no_does_not_turn_it_back_on() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    assert!(place.text().contains("[telemetry]\nusage = false\n"));
    copy_is(&place, true, false);
    let replace = |text: &str| {
        let beside = place.file().with_extension("new");
        fs::write(&beside, text).unwrap();
        fs::rename(&beside, place.file()).unwrap();
    };
    replace("[alert.day_cost]\non = true\nusd = 20.0\n");
    let (_, times) = place.look(&mut keeping);
    // What it says that is new is taken in.
    assert_eq!(times, 1);
    let said = place.said();
    assert_eq!(said.get("telemetry.usage"), Some(&json!(false)));
    assert_eq!(said["alert.reset"], json!({ "on": false }));
    assert_eq!(said["alert.day_cost"], json!({ "on": true, "usd": 20.0 }));
    copy_is(&place, true, false);
    let text = place.text();
    assert!(
        text.contains("usage = false") && text.contains("[alert.reset]"),
        "{text}"
    );
    // Again, for a Pacer that starts then.
    replace("[alert.day_cost]\non = true\nusd = 20.0\n");
    place.look(&mut place.keeping());
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    copy_is(&place, true, false);
    assert!(place.text().contains("usage = false"));
}

/// Of a file that Pacer has no record of nobody can say whether it is older than the store:
/// a no to telling Pacer's makers wins, and a yes in it is not taken in.
#[cfg(feature = "online")]
#[test]
fn without_a_record_of_the_file_a_no_wins_and_a_yes_waits() {
    // An earlier Pacer's no beside the store, and dotfiles from another computer that say yes.
    let place = Place::new();
    let folder = place.here().data.join("reports");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("switches.json"),
        r#"{"crashes":true,"usage":false}"#,
    )
    .unwrap();
    place.write("[telemetry]\ncrashes = true\nusage = true\n");
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    assert_eq!(times, 1);
    // A yes is not written into the store as said: it holds as nothing said does.
    assert!(!place.said().contains_key("telemetry.crashes"));
    copy_is(&place, true, false);
    assert_eq!(place.text(), "[telemetry]\ncrashes = true\nusage = false\n");
    // Nor where the copy says that nobody turned either.
    let place = Place::new();
    fs::create_dir_all(place.here().data.join("reports")).unwrap();
    let switches = place.here().data.join("reports/switches.json");
    fs::write(&switches, r#"{"crashes":true,"usage":true}"#).unwrap();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    // A no in such a file beats a yes in the store, whichever was said first.
    let place = Place::new();
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.write("[telemetry]\nusage = false\n");
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    copy_is(&place, true, false);
    // Once Pacer has seen the file, a yes typed in it is taken in.
    place.write(&place.text().replace("usage = false", "usage = true"));
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(place.said()["telemetry.usage"], json!(true));
    copy_is(&place, true, true);
}

/// Without a record, the file fills only what the store has no word of: a value that was taken
/// back is a word too.
#[test]
fn without_a_record_of_the_file_the_store_holds() {
    let place = Place::new();
    place.set(reset(), Some(json!({ "on": false })));
    let color = SettingName::ProjectColor(pacer_domain::ProjectId::new("git:x/a"));
    place.set(color.clone(), Some(json!({ "hex": "#000000" })));
    place.set(color, None);
    place.write(
        "[alert.reset]\non = true\n\n[alert.early_reset]\non = false\n\n\
         [project.color.\"git:x/a\"]\nhex = \"#ffffff\"\n",
    );
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    let said = place.said();
    assert_eq!(said["alert.reset"], json!({ "on": false }));
    assert_eq!(said["alert.early_reset"], json!({ "on": false }));
    assert!(!said.contains_key("project.color/git:x%2Fa"));
    let text = place.text();
    assert!(text.contains("[alert.reset]\non = false\n"), "{text}");
    assert!(!text.contains("#ffffff"), "{text}");
}

/// The daemon is not the only one that keeps the file: a command does where no daemon of its
/// version runs. What it wrote, and its record of that, the daemon reads at its next look.
#[test]
fn a_record_is_read_again_at_each_look() {
    let place = Place::new();
    let mut daemon = place.keeping();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut daemon);
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    assert!(place.text().contains("on = true"));
    // Then at the daemon's API, before its thread looks.
    place.set(reset(), Some(json!({ "on": false })));
    let (_, times) = place.look(&mut daemon);
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
    assert_eq!(times, 0);
    assert!(place.text().contains("[alert.reset]\non = false\n"));
}

/// A Pacer that ends between the file and its record of it, as a daemon that is stopped can,
/// leaves a file that says what it wrote. That is nobody's change: what was set after it is not
/// taken back by it.
#[test]
fn a_file_that_a_pacer_ended_before_recording_takes_nothing_back() {
    let place = Place::new();
    let records = place.here().data.join(super::super::LAST);
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    let before = fs::read_to_string(&records).unwrap();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut place.keeping());
    assert!(place.text().contains("[alert.reset]\non = false\n"));
    // As a look that ended after the file and before the record that it wrote it.
    let mut ended: serde_json::Value = serde_json::from_str(&before).unwrap();
    ended["files"][0]["writing"] = json!(place.text());
    fs::write(&records, ended.to_string()).unwrap();
    // Then at the daemon's API, and no daemon to write it in the file.
    place.set(reset(), Some(json!({ "on": true })));
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    assert_eq!(place.said()["alert.reset"], json!({ "on": true }));
    assert!(place.text().contains("[alert.reset]\non = true\n"));
}

/// What a look is about to write is in the record before the file is, so a Pacer that ends
/// between the two leaves a record that knows the file as its own.
#[test]
fn what_is_about_to_be_written_is_recorded_before_the_file() {
    let place = Place::new();
    let records = place.here().data.join(super::super::LAST);
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    place.set(reset(), Some(json!({ "on": false })));
    let seen = Arc::new(Mutex::new(None));
    let (file, kept, at) = (place.file(), Arc::clone(&seen), records.clone());
    let mut keeping = place.keeping().before_write(move || {
        let record: serde_json::Value =
            serde_json::from_slice(&fs::read(&at).unwrap()).unwrap();
        let on_disk = fs::read_to_string(&file).unwrap();
        *kept.lock().unwrap() = Some((record["files"][0]["writing"].clone(), on_disk));
    });
    place.look(&mut keeping);
    let (writing, before) = seen.lock().unwrap().take().expect("it wrote");
    // The file was not yet what it was about to be.
    assert!(before.contains("on = true"), "{before}");
    assert_eq!(writing, json!(place.text()));
    assert!(place.text().contains("on = false"));
}

/// Records outlive the file. One that was deleted and made anew by a Pacer that ended before
/// its record of that must not take the old record of the same place for its own: a setting
/// made since would be taken back by what the new file says.
#[test]
fn a_file_that_was_deleted_and_made_anew_by_a_pacer_that_ended_takes_nothing_back() {
    let place = Place::new();
    let records = place.here().data.join(super::super::LAST);
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    fs::remove_file(place.file()).unwrap();
    place.set(reset(), Some(json!({ "on": false })));
    // The records as they are when the Pacer ends, between its record and its write.
    let ended = Arc::new(Mutex::new(String::new()));
    let (kept, at) = (Arc::clone(&ended), records.clone());
    let mut keeping = place
        .keeping()
        .before_write(move || *kept.lock().unwrap() = fs::read_to_string(&at).unwrap());
    place.look(&mut keeping);
    assert!(place.text().contains("[alert.reset]\non = false\n"));
    fs::write(&records, ended.lock().unwrap().as_str()).unwrap();
    // Then at the daemon's API.
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    assert_eq!(place.said()["alert.reset"], json!({ "on": true }));
    assert!(place.text().contains("[alert.reset]\non = true\n"));
}

/// A shell with other variables than the daemon names another file. Its record is of that
/// one, and the daemon's of its own stays.
#[test]
fn each_file_has_a_record_of_its_own() {
    let place = Place::new();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut place.keeping());
    place.set(reset(), Some(json!({ "on": true })));
    let mut here = place.here();
    here.settings = place.folder.join("elsewhere/settings.toml");
    let elsewhere = here.settings.clone();
    let store = Arc::clone(&place.store) as Arc<dyn Store>;
    let mut other = Keeping::new(here, store).called(HERE).meanwhile(|| {});
    place.look(&mut other);
    assert!(
        fs::read_to_string(&elsewhere)
            .unwrap()
            .contains("on = true")
    );
    // The daemon's file, by a daemon that starts now: it says what it said before the change.
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(place.said()["alert.reset"], json!({ "on": true }));
    assert_eq!(times, 0);
    assert!(place.text().contains("[alert.reset]\non = true\n"));
}

/// A tool that writes the file in parts leaves one for a moment that can be read, and says
/// what nobody meant: `usd = 2` of `usd = 250.0`. Nothing is taken in until it stays the same.
#[test]
fn what_is_being_written_is_taken_in_once_it_stays_as_it_is() {
    let place = Place::new();
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut place.keeping());
    let full = format!(
        "{}\n[alert.day_cost]\non = true\nusd = 250.0\n",
        place.text()
    );
    let half = full.strip_suffix("50.0\n").unwrap();
    place.write(half);
    let (file, rest) = (place.file(), full.clone());
    let mut keeping = place
        .keeping()
        .meanwhile(move || fs::write(&file, &rest).unwrap());
    let (_, times) = place.look(&mut keeping);
    assert_eq!(place.said().get("alert.day_cost"), None);
    assert_eq!(times, 0);
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(
        place.said()["alert.day_cost"],
        json!({ "on": true, "usd": 250.0 })
    );
}

/// A store made anew on the same computer, as after its data folder was deleted, has another
/// id: the table of its computer's name is its own all the same, where it has said nothing of
/// this computer yet. Where it has, it keeps a table of its own and says why.
#[test]
fn a_store_made_anew_on_the_same_computer_takes_its_table() {
    let before = "[computer.\"Acme laptop\"]\nid = \"w0\"\n\n\
                  [computer.\"Acme laptop\".alerts]\non = false\n";
    let place = Place::new();
    place.write(before);
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!((shown.problems, times), (vec![], 1));
    assert_eq!(place.said()["alerts.on"], json!(false));
    assert_eq!(place.text(), before.replace("w0", "w1"));

    let place = Place::new();
    place.set(SettingName::OnlinePrices, Some(json!(false)));
    place.write(before);
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    assert!(!place.said().contains_key("alerts.on"));
    assert_eq!(shown.problems.len(), 1, "{:?}", shown.problems);
    assert_eq!(shown.problems[0].line, 1);
    let problem = &shown.problems[0].problem;
    assert!(
        problem.contains("[computer.\"Acme laptop (w1)\"]"),
        "{problem}"
    );
    let text = place.text();
    assert!(text.starts_with(before), "{text}");
    assert!(
        text.ends_with(
            "[computer.\"Acme laptop (w1)\"]\nid = \"w1\"\n\n\
             [computer.\"Acme laptop (w1)\".online]\nprices = false\n"
        ),
        "{text}"
    );
}

/// A store copied to another computer keeps its id, as its records do (`machine` in
/// `core/docs/record-format.md`): its table is told from the other's by the file it is in, and
/// neither takes or renames the other's.
#[test]
fn a_copied_store_on_another_computer_has_a_table_of_its_own() {
    let place = Place::new();
    let file = |inode| StoreFile {
        made: Some(UtcMs(1_765_000_000_000)),
        inode: Some(inode),
        extras: Extras::default(),
    };
    let laptop = Arc::new(MemoryStore::with_id(WriterId::new("w1")).in_file(file(4711)));
    let desk = Arc::new(MemoryStore::with_id(WriterId::new("w1")).in_file(file(815)));
    let on = |store: &MemoryStore, on: bool| {
        super::store(store, vec![(SettingName::AlertsOn, Some(json!(on)))]).unwrap();
    };
    on(&laptop, true);
    // Changed on the desk after it was copied there.
    on(&desk, false);
    let computer = |store: &Arc<MemoryStore>, name: &str, data: &str| {
        let mut here = place.here();
        here.data = place.folder.join(data);
        fs::create_dir_all(&here.data).unwrap();
        let keeping = Keeping::new(here, Arc::clone(store) as Arc<dyn Store>);
        keeping.called(name).meanwhile(|| {})
    };
    let mut on_the_laptop = computer(&laptop, "Acme laptop", "data");
    let mut on_the_desk = computer(&desk, "Globex desk", "data-desk");
    let alerts = |store: &MemoryStore| {
        let all = pacer_engine::settings_here(store).unwrap().into_iter();
        let on = all.filter(|(name, _)| *name == SettingName::AlertsOn);
        on.map(|(_, change)| change.value).next().flatten()
    };
    on_the_laptop.look(true, &mut |changes| store(&laptop, changes));
    on_the_desk.look(true, &mut |changes| store(&desk, changes));
    let text = place.text();
    // Neither takes the other's table, at any look, nor what it says.
    for _ in 0..2 {
        on_the_laptop.look(true, &mut |changes| store(&laptop, changes));
        assert_eq!(place.text(), text, "after the laptop's look");
        on_the_desk.look(true, &mut |changes| store(&desk, changes));
        assert_eq!(place.text(), text, "after the desk's look");
    }
    assert_eq!(alerts(&laptop), Some(json!(true)));
    assert_eq!(alerts(&desk), Some(json!(false)));
    assert!(
        text.contains("[computer.\"Acme laptop\"]\nid = \"w1.1765000000000.4711\"\n"),
        "{text}"
    );
    assert!(
        text.contains("[computer.\"Globex desk\"]\nid = \"w1.1765000000000.815\"\n"),
        "{text}"
    );
}

/// An older Pacer, which knew only the copy beside the store, was told no after this one had
/// stored a yes, as after a downgrade: at the next start of this one the no holds. A yes said
/// after the no holds as well.
#[cfg(feature = "online")]
#[test]
fn a_no_beside_the_store_later_than_its_yes_holds_at_the_next_start() {
    use pacer_reports::consent::Consent;
    let place = Place::new();
    let folder = place.here().data.join("reports");
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.look(&mut place.keeping());
    copy_is(&place, true, true);
    let no = Consent {
        crashes: true,
        usage: false,
    };
    no.write(&folder).unwrap();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    assert_eq!(times, 1);
    copy_is(&place, true, false);
    // The yes said after it.
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    no.write(&folder).unwrap();
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let switches = fs::File::options()
        .write(true)
        .open(folder.join("switches.json"));
    switches.unwrap().set_modified(long_ago).unwrap();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    assert_eq!(place.said()["telemetry.usage"], json!(true));
    copy_is(&place, true, true);
}

/// Turned off and on again at the API before the thread that keeps the file looked: on, as the
/// last word was.
#[cfg(feature = "online")]
#[test]
fn off_and_on_again_at_the_api_between_two_looks_is_on() {
    let place = Place::new();
    let (mut keeping, told) = shared(&place);
    place.look(&mut keeping);
    at_the_api(
        &place,
        &told,
        SettingName::TelemetryUsage,
        json!(false),
        true,
    );
    copy_is(&place, true, false);
    at_the_api(
        &place,
        &told,
        SettingName::TelemetryUsage,
        json!(true),
        true,
    );
    place.look(&mut keeping);
    copy_is(&place, true, true);
    // And the other way round.
    at_the_api(
        &place,
        &told,
        SettingName::TelemetryUsage,
        json!(true),
        true,
    );
    at_the_api(
        &place,
        &told,
        SettingName::TelemetryUsage,
        json!(false),
        true,
    );
    place.look(&mut keeping);
    copy_is(&place, true, false);
}

/// An "off" at the API that the store does not take, as one that is busy for longer than the
/// daemon waits: it is off beside the store all the same, stays off at the next look, and is
/// stored at the next start.
#[cfg(feature = "online")]
#[test]
fn an_off_that_the_store_does_not_take_is_off_beside_it_and_stays_off() {
    let place = Place::new();
    let (mut keeping, told) = shared(&place);
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.look(&mut keeping);
    copy_is(&place, true, true);
    at_the_api(
        &place,
        &told,
        SettingName::TelemetryUsage,
        json!(false),
        false,
    );
    copy_is(&place, true, false);
    place.look(&mut keeping);
    copy_is(&place, true, false);
    assert_eq!(place.said()["telemetry.usage"], json!(true));
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    copy_is(&place, true, false);
}

/// Another file put in the file's place, as `chezmoi apply` or a `git checkout` do.
fn put_back(place: &Place, text: &str) {
    let beside = place.file().with_extension("new");
    fs::write(&beside, text).unwrap();
    fs::rename(&beside, place.file()).unwrap();
}

/// The one line said of the file, which is of `word`.
fn one_line_of(shown: &pacer_api::SettingsFile, word: &str) {
    let lines = problems(shown);
    let command = format!("`pacer telemetry {word} on`");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(&format!("telemetry.{word}:")) && lines[0].contains(&command),
        "{lines:?}"
    );
}

/// An older copy of the file put back, as from dotfiles, has a yes that Pacer wrote there
/// before it was turned off: nobody can say that somebody typed it, so it stays off, the file
/// says how to turn it on, and Pacer's no is written there again. What else the copy brings
/// back is taken in as any change is.
#[test]
fn a_yes_that_pacer_wrote_before_and_is_put_back_stays_off() {
    let place = Place::new();
    let mut keeping = place.keeping();
    // Turned on in the app, and the file kept with somebody's dotfiles then.
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut keeping);
    let older = place.text();
    assert!(older.contains("usage = true"), "{older}");
    // Then turned off, and the reset alert with it.
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    assert!(place.text().contains("usage = false"));
    put_back(&place, &older);
    let (shown, times) = place.look(&mut keeping);
    let said = place.said();
    assert_eq!(said["telemetry.usage"], json!(false));
    assert_eq!(said["alert.reset"], json!({ "on": true }));
    assert_eq!(times, 1);
    #[cfg(feature = "online")]
    copy_is(&place, true, false);
    let text = place.text();
    assert!(
        text.contains("usage = false") && text.contains("on = true"),
        "{text}"
    );
    one_line_of(&shown, "usage");
    // Said again while the file is as Pacer wrote it, also by a Pacer that starts then, and
    // after another setting changed.
    place.set(reset(), Some(json!({ "on": false })));
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    one_line_of(&shown, "usage");
    // Put back again, the same.
    put_back(&place, &older);
    let (shown, _) = place.look(&mut keeping);
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    one_line_of(&shown, "usage");
    // Turned on as somebody does that: on, written there, and nothing more said.
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    let (shown, _) = place.look(&mut keeping);
    assert!(problems(&shown).is_empty(), "{:?}", problems(&shown));
    assert!(place.text().contains("usage = true"));
}

/// A yes typed where no file that Pacer wrote said yes to that switch is taken in, as before.
/// In the same edit, the other switch put back to the yes that Pacer wrote before stays off.
#[test]
fn a_yes_typed_where_pacer_never_wrote_one_is_taken_in() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::TelemetryCrashes, Some(json!(true)));
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.look(&mut keeping);
    let older = place.text();
    assert!(older.contains("crashes = true\nusage = false\n"), "{older}");
    place.set(SettingName::TelemetryCrashes, Some(json!(false)));
    place.look(&mut keeping);
    // Usage typed on, with crashes as the older copy had it.
    place.write(&older.replace("usage = false", "usage = true"));
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    let said = place.said();
    assert_eq!(said["telemetry.usage"], json!(true));
    assert_eq!(said["telemetry.crashes"], json!(false));
    #[cfg(feature = "online")]
    copy_is(&place, false, true);
    assert!(place.text().contains("crashes = false\nusage = true\n"));
    one_line_of(&shown, "crashes");
}

/// A no in the file is taken in wherever it is new, also from an older copy that was put back,
/// in which a yes that Pacer wrote stays off.
#[test]
fn a_no_in_the_file_is_always_taken_in() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::TelemetryCrashes, Some(json!(false)));
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.look(&mut keeping);
    let older = place.text();
    assert!(older.contains("crashes = false\nusage = true\n"), "{older}");
    // Crashes turned on in the app, usage off.
    place.set(SettingName::TelemetryCrashes, Some(json!(true)));
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.look(&mut keeping);
    put_back(&place, &older);
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    let said = place.said();
    assert_eq!(said["telemetry.crashes"], json!(false));
    assert_eq!(said["telemetry.usage"], json!(false));
    #[cfg(feature = "online")]
    copy_is(&place, false, false);
    assert!(place.text().contains("crashes = false\nusage = false\n"));
    one_line_of(&shown, "usage");
    // And typed, where the store says yes.
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.look(&mut keeping);
    place.write(&place.text().replace("usage = true", "usage = false"));
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    assert_eq!(place.said()["telemetry.usage"], json!(false));
    assert!(problems(&shown).is_empty(), "{:?}", problems(&shown));
}
