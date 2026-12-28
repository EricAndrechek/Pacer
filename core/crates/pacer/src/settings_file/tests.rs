use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use pacer_domain::{ProjectId, ProviderId, SettingChange, UtcMs, WriterId};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, Store, StoreResult};
use serde_json::{Value, json};

use super::*;

/// What the review of the file's rules found: how it is kept when it is replaced, stale, half
/// written or another store's, and the switches of reports.
mod kept;

const HERE: &str = "Acme laptop";

/// A home of its own, with a store whose settings of this computer are those of `w1`, as on
/// the page.
struct Place {
    folder: PathBuf,
    store: Arc<MemoryStore>,
}

impl Place {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("pacer-settings-file-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(folder.join("data")).unwrap();
        Self {
            folder,
            store: Arc::new(MemoryStore::with_id(WriterId::new("w1"))),
        }
    }

    fn here(&self) -> Locations {
        Locations {
            home: self.folder.clone(),
            data: self.folder.join("data"),
            usual_data: self.folder.join("data"),
            config: self.folder.join("config"),
            settings: self.file(),
        }
    }

    fn file(&self) -> PathBuf {
        self.folder.join("config/pacer/settings.toml")
    }

    fn text(&self) -> String {
        fs::read_to_string(self.file()).unwrap()
    }

    fn write(&self, text: &str) {
        fs::create_dir_all(self.file().parent().unwrap()).unwrap();
        fs::write(self.file(), text).unwrap();
    }

    fn keeping(&self) -> Keeping {
        let store = Arc::clone(&self.store) as Arc<dyn Store>;
        Keeping::new(self.here(), store)
            .called(HERE)
            .meanwhile(|| {})
    }

    /// One look, and how many times it stored something.
    fn look(&self, keeping: &mut Keeping) -> (SettingsFile, usize) {
        let mut times = 0;
        let mut set = |changes| {
            times += 1;
            store(&self.store, changes)
        };
        let shown = keeping.look(true, &mut set);
        (shown, times)
    }

    /// What the store says, by name.
    fn said(&self) -> BTreeMap<String, Value> {
        let all = settings_here(self.store.as_ref()).unwrap().into_iter();
        let said = all.filter_map(|(name, change)| Some((name.key(), change.value?)));
        said.collect()
    }

    fn set(&self, name: SettingName, value: Option<Value>) {
        store(&self.store, vec![(name, value)]).unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.file(), fs::Permissions::from_mode(0o600));
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// As the engine would, each change later than the last.
fn store(store: &MemoryStore, changes: Vec<(SettingName, Option<Value>)>) -> StoreResult<()> {
    static AT: AtomicI64 = AtomicI64::new(1_766_000_000_000);
    let settings = changes.into_iter().map(|(name, value)| {
        let value = value.map(|value| name.settle(&value).unwrap());
        let at = UtcMs(AT.fetch_add(1, Ordering::Relaxed));
        name.change(value, at, store.id().clone())
    });
    let batch = Batch {
        settings: settings.collect(),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command)?;
    ledger.apply(batch, &FlatRules::default()).map(drop)
}

fn examples() -> Vec<SettingChange> {
    let page = include_str!("../../../../docs/settings.md");
    let lines = page.lines().filter(|line| line.starts_with('{'));
    lines
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn reset() -> SettingName {
    SettingName::AlertReset
}

/// Every example of `core/docs/settings.md`, written as the file has it.
const ALL: &str = r##"# Pacer's settings. What is set anywhere, as in the app or with `pacer config`, is written
# here, and what is changed here is taken in. Each one, and what this file is:
# https://github.com/EricAndrechek/Pacer/blob/main/core/docs/settings.md

[account.name."anthropic/acme"]
name = "Work"

[alert.day_cost]
on = true
usd = 50.0

[alert.day_summary]
hour = 21
on = true

[alert.early_reset]
on = false

[alert.estimates]
on = true

[alert.limit.claude-code.week]
on = true
at = [75, 90]

[alert.login]
on = false

[alert.reset]
on = true

[alert.rule.r1]
above = 300.0
account = "anthropic/acme"
metric = "week_cost"
name = "Busy week"
on = true

[collection.c1]
hex = "#eb5757"
name = "Acme"
order = 1
except = ["git:github.com/acme/legacy"]
inside = ["c2"]
projects = ["git:github.com/acme/app"]

[menubar]
icon = "rings"
icon_limit = "week"
chips = [
  { show = "icon" },
  { limit = "week", show = "used" },
  { account = "anthropic/acme", limit = "week|Large|", show = "used" },
  { show = "cost_today" },
]
rings = ["week", "week|Large|"]

[project.budget."git:github.com/acme/app"]
day_usd = 20.0
on = true
week_usd = 80.0

[project.color."git:github.com/acme/app"]
hex = "#2f80ed"

[project.pair."folder:w1:/w/app"."git:github.com/acme/app"]
one = true
other = "git:github.com/acme/app"
project = "folder:w1:/w/app"

[telemetry]
crashes = true
usage = false

[computer."Acme laptop"]
id = "w1"

[computer."Acme laptop".alerts]
on = true

[computer."Acme laptop".api.port]
address = "127.0.0.1"
on = true
port = 7223

[computer."Acme laptop".collection.folders.c1]
folders = ["/w/acme", "/w/**/acme-*"]

[computer."Acme laptop".desktop.folders]
folders = ["/w/Claude-Acme"]

[computer."Acme laptop".online]
desktop = true

[computer."Acme laptop".spare.folders]
folders = ["~/work/acme", "/w/batch"]
"##;

/// The page's examples, in a store.
fn everything() -> Place {
    let place = Place::new();
    let batch = Batch {
        settings: examples(),
        ..Batch::default()
    };
    let mut ledger = place.store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    place
}

#[test]
fn every_setting_on_the_page_is_written_and_read_back_as_it_was() {
    let place = everything();
    let (shown, _) = place.look(&mut place.keeping());
    assert_eq!(shown.problems, vec![]);
    assert_eq!(shown.trouble, None);
    assert_eq!(place.text(), ALL);
    // Into a store that has none of them yet, as on a new computer with somebody's dotfiles:
    // all but a yes to telling Pacer's makers, which only an edit of a file that Pacer saw
    // says. It holds as nothing said does, which is on, and stays in the file.
    let new = Place::new();
    new.write(ALL);
    let (shown, times) = new.look(&mut new.keeping());
    assert_eq!((shown.problems, times), (vec![], 1));
    let mut all = place.said();
    all.retain(|key, _| !key.starts_with("alerts.muted_until") && key != "telemetry.crashes");
    assert_eq!(new.said(), all);
    assert_eq!(new.text(), ALL);
    // Each value letter for letter as it was stored.
    for (key, value) in &all {
        assert_eq!(new.said()[key].to_string(), value.to_string(), "{key}");
    }
}

/// For a gate that cannot open the store: this computer's table, by the name that Pacer wrote it
/// under, and nobody else's.
#[test]
fn the_folders_that_wait_for_spare_capacity_are_read_from_the_file_alone() {
    let place = everything();
    let folders = || super::spare_folders(&place.here());
    assert_eq!(folders(), None);
    place.look(&mut place.keeping());
    let named = ["~/work/acme", "/w/batch"].map(str::to_owned).to_vec();
    assert_eq!(folders(), Some(named));
    place.write(&place.text().replace(HERE, "Globex desk"));
    assert_eq!(folders(), None);
    place.write("[computer.\"Acme laptop\".spare.folders]\nfolders = \"~/work\"\n");
    assert_eq!(folders(), None);
    place.write("not a file of settings");
    assert_eq!(folders(), None);
}

#[test]
fn a_file_that_is_not_there_is_written_from_the_store() {
    let place = Place::new();
    place.set(reset(), Some(json!({ "on": false })));
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!((shown.trouble, times), (None, 0));
    assert!(
        place.text().ends_with("\n[alert.reset]\non = false\n"),
        "{}",
        place.text()
    );
    assert_eq!(shown.path, place.file().display().to_string());
}

#[test]
fn leaving_takes_away_a_file_nobody_set_anything_in_and_keeps_any_other() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.look(&mut keeping);
    assert_eq!(place.text(), form::HEADER);
    super::remove_if_untouched(&place.here());
    assert!(!place.file().exists());
    assert!(!place.file().parent().unwrap().exists());

    place.set(reset(), Some(json!({ "on": false })));
    let mut keeping = place.keeping();
    place.look(&mut keeping);
    super::remove_if_untouched(&place.here());
    assert!(place.text().contains("[alert.reset]"));
    place.write("# mine\n");
    super::remove_if_untouched(&place.here());
    assert_eq!(place.text(), "# mine\n");
}

#[test]
fn an_empty_file_or_one_of_comments_takes_nothing_back_and_is_written_anew() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    for (text, kept) in [
        ("", form::HEADER),
        ("\n  \n", form::HEADER),
        ("# mine\n", "# mine\n"),
    ] {
        place.write(text);
        let (shown, times) = place.look(&mut keeping);
        assert_eq!((shown.problems.len(), times), (0, 0), "{text:?}");
        assert_eq!(place.said().len(), 1, "{text:?}");
        let text = place.text();
        assert!(
            text.starts_with(kept) && text.contains("[alert.reset]"),
            "{text}"
        );
    }
}

#[test]
fn a_file_that_cannot_be_read_changes_nothing_and_is_left_as_it_is() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    // Half written, or half typed.
    for broken in [
        "[alert.reset]\non = fa",
        "[alert.reset]\non = false\n\n[alert.day_cost\n",
        "[alert.reset]\non = false\non = true\n",
    ] {
        place.write(broken);
        let (shown, times) = place.look(&mut keeping);
        assert_eq!(times, 0);
        assert_eq!(place.text(), broken);
        assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
        let [problem] = &shown.problems[..] else {
            panic!("{:?}", shown.problems);
        };
        assert!(problem.problem.starts_with("cannot be read as TOML"));
        assert!(problem.line >= 2, "{broken:?}: {problem:?}");
    }
    // Nor is it written over after that, as long as it cannot be read.
    place.set(reset(), Some(json!({ "on": true })));
    place.look(&mut keeping);
    assert_eq!(place.text(), "[alert.reset]\non = false\non = true\n");
}

#[test]
fn what_cannot_be_used_is_said_by_its_line_and_left_and_the_rest_is_taken_in() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::AlertDayCost, Some(json!({ "usd": 50 })));
    place.look(&mut keeping);
    let text = "\
[alert.day_cost]
on = true
usd = \"lots\"

[alert.reset]
on = false

[alert.moon]
on = true

[online]
limits = false

[computer.\"Acme laptop\".project.color.\"git:x/a\"]
hex = \"#000000\"

[computer.\"Acme laptop\".api.port]
port = 0
";
    place.write(text);
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    let lines: Vec<_> = shown
        .problems
        .iter()
        .map(|it| (it.line, it.problem.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (1, "usd is not a number"),
            (
                8,
                "is no setting that this Pacer knows, and is left as it is"
            ),
            (
                11,
                "is of one computer alone, and is read under [computer.\"Acme laptop\"]"
            ),
            (
                14,
                "holds for every computer, and is read at the top of the file, not under \
                 [computer]"
            ),
            (17, "port is not a number from 1 to 65535"),
        ]
    );
    assert_eq!(shown.problems[0].name.as_deref(), Some("alert.day_cost"));
    // The rest holds, and what was set before stays as it was.
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
    assert_eq!(
        place.said()["alert.day_cost"],
        json!({ "on": true, "usd": 50.0 })
    );
    // But for the id of the computer, which the table of its name had not yet.
    let claimed = text.replacen(
        "[computer.\"Acme laptop\".",
        "[computer.\"Acme laptop\"]\nid = \"w1\"\n\n[computer.\"Acme laptop\".",
        1,
    );
    assert_eq!(place.text(), claimed);
    // What cannot be read under it takes nothing back either.
    place.write("project = 5\n[alert.reset]\non = false\n");
    let color = SettingName::ProjectColor(ProjectId::new("git:x/a"));
    place.set(color, Some(json!({ "hex": "#000000" })));
    let (shown, _) = place.look(&mut keeping);
    assert_eq!(shown.problems[0].line, 1);
    assert!(place.said().contains_key("project.color/git:x%2Fa"));
    assert!(!place.text().contains("#000000"), "{}", place.text());
}

/// A line that is missing changes nothing: what the store has is written there again. Only
/// `pacer config unset`, the app or the API take a setting back.
#[test]
fn a_line_that_is_taken_out_is_written_again() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(reset(), Some(json!({ "on": false })));
    place.set(SettingName::AlertsOn, Some(json!(true)));
    place.look(&mut keeping);
    let text = place.text();
    let without = text.replace("[alert.reset]\non = false\n", "");
    assert_ne!(without, text);
    place.write(&without);
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
    assert!(place.text().contains("[alert.reset]\non = false\n"));
    // Also by another Pacer, which never saw the line.
    let _ = fs::remove_file(place.here().data.join(LAST));
    place.write(&without);
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
    assert!(place.text().contains("[alert.reset]\non = false\n"));
    // Taken back elsewhere, as by `pacer config unset`, it is taken out.
    place.set(reset(), None);
    place.look(&mut keeping);
    assert!(!place.text().contains("[alert.reset]"), "{}", place.text());
}

#[test]
fn what_somebody_writes_is_taken_in_with_their_comments_and_order() {
    let place = Place::new();
    let mut keeping = place.keeping();
    let text = "\
# Mine.
[alert.limit.claude-code.week]
at = [90] # not before
on = true

[alert.reset] # when one ends
on = false
";
    place.write(text);
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    assert_eq!(
        place.said()["alert.limit/claude-code/week"],
        json!({ "at": [90], "on": true })
    );
    assert_eq!(place.text(), text);
    // What another door changes is written in its place, and the rest stays as it was.
    place.set(reset(), Some(json!({ "on": true })));
    let alert = SettingName::AlertLimit {
        agent: ProviderId::new("claude-code"),
        limit: "week".to_owned(),
    };
    place.set(alert, Some(json!({ "at": [75, 90], "on": true })));
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    assert_eq!(
        place.text(),
        text.replace("[90] # not", "[75, 90] # not")
            .replace("on = false", "on = true")
    );
    // Taken back elsewhere, it is taken out.
    place.set(reset(), None);
    place.look(&mut keeping);
    assert!(!place.text().contains("[alert.reset]"), "{}", place.text());
    assert!(place.text().starts_with("# Mine.\n[alert.limit"));
}

#[test]
fn what_pacer_wrote_itself_is_not_taken_in_again() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    place.set(reset(), Some(json!({ "on": true })));
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    // Also by the next Pacer that starts, and it writes nothing.
    let written = place.text();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    assert_eq!(place.text(), written);
    // Unless it is something else by then: what is in the file now is the latest.
    place.write(&written.replace("on = true", "on = false"));
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
}

#[test]
fn a_link_stays_a_link_and_what_it_leads_to_is_written() {
    let place = Place::new();
    let dotfiles = place.folder.join("dotfiles/pacer");
    fs::create_dir_all(&dotfiles).unwrap();
    fs::write(
        dotfiles.join("settings.toml"),
        "[alert.reset]\non = false\n",
    )
    .unwrap();
    fs::create_dir_all(place.file().parent().unwrap()).unwrap();
    symlink(dotfiles.join("settings.toml"), place.file()).unwrap();
    let mut keeping = place.keeping();
    let (shown, times) = place.look(&mut keeping);
    assert_eq!((shown.trouble, times), (None, 1));
    place.set(SettingName::AlertsOn, Some(json!(false)));
    place.look(&mut keeping);
    assert!(fs::symlink_metadata(place.file()).unwrap().is_symlink());
    let real = fs::read_to_string(dotfiles.join("settings.toml")).unwrap();
    assert!(
        real.ends_with("[computer.\"Acme laptop\".alerts]\non = false\n"),
        "{real}"
    );
    assert!(
        keeping
            .folders()
            .contains(&dotfiles.canonicalize().unwrap())
    );
    assert_eq!(keeping.names(), [OsString::from("settings.toml")]);
    // One that leads nowhere is not replaced by a file.
    fs::remove_file(dotfiles.join("settings.toml")).unwrap();
    let (shown, _) = place.look(&mut keeping);
    assert!(shown.trouble.unwrap().contains("leads nowhere"));
    assert!(fs::symlink_metadata(place.file()).unwrap().is_symlink());
    assert_eq!(place.said().len(), 2);
}

#[test]
fn one_that_cannot_be_written_is_still_read() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.write("[alert.reset]\non = false\n");
    fs::set_permissions(place.file(), fs::Permissions::from_mode(0o444)).unwrap();
    place.set(SettingName::AlertsOn, Some(json!(false)));
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    assert_eq!(
        shown.trouble.as_deref(),
        Some("Pacer cannot write it: it is read-only.")
    );
    assert_eq!(place.said()["alert.reset"], json!({ "on": false }));
    assert_eq!(place.text(), "[alert.reset]\non = false\n");
    // As a tool such as Nix writes it again.
    fs::set_permissions(place.file(), fs::Permissions::from_mode(0o644)).unwrap();
    place.write("[alert.reset]\non = true\n");
    fs::set_permissions(place.file(), fs::Permissions::from_mode(0o444)).unwrap();
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    assert_eq!(place.said()["alert.reset"], json!({ "on": true }));
}

#[test]
fn each_computer_reads_and_writes_its_own_table_alone() {
    let place = Place::new();
    let text = "\
[computer.\"Globex desk\".alerts]
on = false

[computer.\"Acme laptop\".alerts]
on = true
";
    place.write(text);
    let mut keeping = place.keeping();
    place.look(&mut keeping);
    assert_eq!(place.said()["alerts.on"], json!(true));
    place.set(SettingName::AlertsOn, Some(json!(false)));
    place.set(SettingName::OnlinePrices, Some(json!(false)));
    place.look(&mut keeping);
    // The one of its name, which had no id, is its own from now on.
    assert_eq!(
        place.text(),
        "\
[computer.\"Globex desk\".alerts]
on = false

[computer.\"Acme laptop\"]
id = \"w1\"

[computer.\"Acme laptop\".alerts]
on = false

[computer.\"Acme laptop\".online]
prices = false
"
    );
}

#[test]
fn a_computer_that_was_renamed_keeps_its_table_and_its_settings() {
    let place = Place::new();
    place.set(SettingName::AlertsOn, Some(json!(false)));
    place.look(&mut place.keeping());
    let mut renamed = place.keeping().called("Globex desk");
    let (_, times) = place.look(&mut renamed);
    assert_eq!(times, 0);
    assert_eq!(place.said()["alerts.on"], json!(false));
    assert!(
        place.text().ends_with(
            "[computer.\"Globex desk\"]\nid = \"w1\"\n\n[computer.\"Globex desk\".alerts]\non = false\n"
        ),
        "{}",
        place.text()
    );
    // Where the new name has a table already, its own keeps the old name, and the other one
    // is left as it is.
    let other = "\n[computer.\"Initech\".alerts]\non = true\n";
    place.write(&format!("{}{other}", place.text()));
    let mut again = place.keeping().called("Initech");
    let (_, times) = place.look(&mut again);
    assert_eq!(times, 0);
    assert_eq!(place.said()["alerts.on"], json!(false));
    let text = place.text();
    assert!(text.contains("[computer.\"Globex desk\".alerts]\non = false\n"));
    assert!(text.ends_with(other), "{text}");
    // As macOS renames one that finds its name taken: the table goes with it, settings and all.
    let mut taken = place.keeping().called("Globex desk (2)");
    let (_, times) = place.look(&mut taken);
    assert_eq!(times, 0);
    assert!(
        place
            .text()
            .contains("[computer.\"Globex desk (2)\"]\nid = \"w1\"\n")
    );
    assert_eq!(place.said()["alerts.on"], json!(false));
}

/// Two computers of the same name, as two laptops that macOS names alike, each with a store of
/// its own: neither reads, writes or renames the other's table.
#[test]
fn two_computers_of_one_name_keep_tables_of_their_own() {
    let place = Place::new();
    let theirs = "\
[computer.\"Acme laptop\"]
id = \"w2\"

[computer.\"Acme laptop\".alerts]
on = false
";
    place.write(theirs);
    place.set(SettingName::AlertsOn, Some(json!(true)));
    let mut keeping = place.keeping();
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    // Which is said, as somebody looking for this computer's settings finds another's there.
    assert_eq!(shown.problems.len(), 1, "{:?}", shown.problems);
    assert_eq!(shown.problems[0].line, 1);
    assert!(
        shown.problems[0]
            .problem
            .contains("under [computer.\"Acme laptop (w1)\"]"),
        "{:?}",
        shown.problems
    );
    assert_eq!(place.said()["alerts.on"], json!(true));
    let text = place.text();
    assert!(text.starts_with(theirs), "{text}");
    assert!(
        text.ends_with(
            "[computer.\"Acme laptop (w1)\"]\nid = \"w1\"\n\n\
             [computer.\"Acme laptop (w1)\".alerts]\non = true\n"
        ),
        "{text}"
    );
    // What is changed in the other's is theirs; what is changed in its own is taken in.
    let changed = text
        .replace(
            "[computer.\"Acme laptop\".alerts]\non = false",
            "[computer.\"Acme laptop\".alerts]\non = true",
        )
        .replace(
            "[computer.\"Acme laptop (w1)\".alerts]\non = true",
            "[computer.\"Acme laptop (w1)\".alerts]\non = false",
        );
    place.write(&changed);
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    assert_eq!(place.said()["alerts.on"], json!(false));
    assert_eq!(place.text(), changed);
    // With theirs gone, its own takes the name, and nothing of it is taken back.
    let (_, mine) = changed
        .split_once("\n[computer.\"Acme laptop (w1)\"]")
        .unwrap();
    place.write(&format!("[computer.\"Acme laptop (w1)\"]{mine}"));
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    assert_eq!(place.said()["alerts.on"], json!(false));
    assert_eq!(
        place.text(),
        "[computer.\"Acme laptop\"]\nid = \"w1\"\n\n[computer.\"Acme laptop\".alerts]\non = false\n"
    );
}

/// As from another computer's dotfiles, or somebody who took out the whole table: what this
/// computer alone had set is not taken back, and is written there again.
#[test]
fn a_file_without_this_computers_table_takes_none_of_its_settings_back() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::AlertsOn, Some(json!(false)));
    place.set(SettingName::OnlinePrices, Some(json!(false)));
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    place.write("[alert.reset]\non = false\n\n[computer.\"Globex desk\".alerts]\non = true\n");
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    assert_eq!(place.said()["alerts.on"], json!(false));
    assert_eq!(place.said()["online.prices"], json!(false));
    let text = place.text();
    assert!(
        text.contains("[computer.\"Acme laptop\".alerts]\non = false\n"),
        "{text}"
    );
    assert!(
        text.contains("[computer.\"Acme laptop\".online]\nprices = false\n"),
        "{text}"
    );
    // Nor one line of it that is taken out.
    place.write(&text.replace("[computer.\"Acme laptop\".online]\nprices = false\n", ""));
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 0);
    assert_eq!(place.said()["online.prices"], json!(false));
    assert!(
        place
            .text()
            .contains("[computer.\"Acme laptop\".online]\nprices = false\n")
    );
}

/// A link made or pointed elsewhere, as Stow or a new dotfiles repository does: another file,
/// of which Pacer has no record, so it only fills what the store has no word of. A "no" that is
/// not in it stays a "no".
#[test]
fn a_file_that_a_link_leads_to_now_takes_nothing_back() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.set(reset(), Some(json!({ "on": false })));
    place.look(&mut keeping);
    assert!(place.text().contains("usage = false"));
    let dotfiles = place.folder.join("dotfiles");
    fs::create_dir_all(&dotfiles).unwrap();
    let one = dotfiles.join("one.toml");
    fs::write(&one, "[alert.day_cost]\non = true\nusd = 50.0\n").unwrap();
    fs::remove_file(place.file()).unwrap();
    symlink(&one, place.file()).unwrap();
    let (_, times) = place.look(&mut keeping);
    assert_eq!(times, 1);
    let said = place.said();
    assert_eq!(said["telemetry.usage"], json!(false));
    assert_eq!(said["alert.reset"], json!({ "on": false }));
    assert_eq!(said["alert.day_cost"], json!({ "on": true, "usd": 50.0 }));
    let written = fs::read_to_string(&one).unwrap();
    assert!(written.contains("usage = false") && written.contains("[alert.reset]"));
    // Pointed at another, by a Pacer that starts then too: what the store said holds, as nobody
    // can say which is the later.
    let other = dotfiles.join("other.toml");
    fs::write(&other, "[alert.reset]\non = true\n").unwrap();
    fs::remove_file(place.file()).unwrap();
    symlink(&other, place.file()).unwrap();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    let said = place.said();
    assert_eq!(said["alert.reset"], json!({ "on": false }));
    assert_eq!(said["telemetry.usage"], json!(false));
    assert!(said.contains_key("alert.day_cost"));
    let text = fs::read_to_string(&other).unwrap();
    assert!(text.contains("[alert.reset]\non = false\n"), "{text}");
    // That one Pacer has seen now: what is changed in it is taken in.
    fs::write(
        &other,
        text.replace("[alert.reset]\non = false\n", "[alert.reset]\non = true\n"),
    )
    .unwrap();
    let (_, times) = place.look(&mut place.keeping());
    assert_eq!(times, 1);
    assert_eq!(place.said()["alert.reset"], json!({ "on": true }));
}

/// One that was in its own place and is moved to the wrong one is not taken back, nor written
/// in its own place again while it is there.
#[test]
fn a_setting_moved_to_the_wrong_part_of_the_file_is_not_taken_back() {
    let place = Place::new();
    let mut keeping = place.keeping();
    place.set(SettingName::OnlineLimits, Some(json!(false)));
    let color = SettingName::ProjectColor(ProjectId::new("git:x/a"));
    place.set(color, Some(json!({ "hex": "#000000" })));
    place.look(&mut keeping);
    let text = place.text();
    let moved = text
        .replace("[computer.\"Acme laptop\".online]", "[online]")
        .replace(
            "[project.color.",
            "[computer.\"Acme laptop\".project.color.",
        );
    assert_ne!(moved, text);
    place.write(&moved);
    let (shown, times) = place.look(&mut keeping);
    assert_eq!(
        (shown.problems.len(), times),
        (2, 0),
        "{:?}",
        shown.problems
    );
    assert_eq!(place.said()["online.limits"], json!(false));
    assert_eq!(
        place.said()["project.color/git:x%2Fa"],
        json!({ "hex": "#000000" })
    );
    assert_eq!(place.text(), moved);
}

#[test]
fn a_mute_is_not_kept_in_the_file() {
    let place = everything();
    place.look(&mut place.keeping());
    assert!(!place.text().contains("muted"));
    place.write(&format!(
        "{}[computer.\"Acme laptop\".alerts.muted_until.claude-code.\"\".week]\n",
        place.text()
    ));
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!(times, 0);
    let problem = shown.problems.last().unwrap();
    assert_eq!(
        problem.problem,
        "is not read from the file, as Pacer changes it by itself"
    );
}

/// No setting has anything in it that opens something, and so the file never has: a token
/// for the API is a file of its own.
#[test]
fn no_setting_in_the_file_is_a_credential() {
    let words = pacer_domain::settings::words().map(|(word, _)| word);
    // A switch for the notices about logins: it holds whether it is on, and nothing else.
    let words = words.filter(|word| *word != "alert.login");
    for word in words {
        for secret in ["token", "secret", "password", "login", "credential"] {
            assert!(!word.contains(secret), "{word}");
        }
    }
    let place = everything();
    place.look(&mut place.keeping());
    for secret in ["token", "secret", "password"] {
        assert!(!place.text().contains(secret));
    }
}

// The copy beside the store is kept only where there is code that sends.
#[cfg(feature = "online")]
#[test]
fn the_switches_beside_the_store_follow_the_store() {
    let place = Place::new();
    let switches = place.here().data.join("reports/switches.json");
    let mut keeping = place.keeping();
    // Nothing said anywhere: nothing written.
    place.look(&mut keeping);
    assert!(!switches.exists());
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.look(&mut keeping);
    let copy = || fs::read_to_string(&switches).unwrap();
    assert_eq!(copy(), r#"{"crashes":true,"usage":false}"#);
    // From the file, as from another computer.
    place.write(
        &place
            .text()
            .replace("usage = false", "usage = true\ncrashes = false"),
    );
    place.look(&mut keeping);
    assert_eq!(copy(), r#"{"crashes":false,"usage":true}"#);
}

/// `pacer telemetry off` turns the copy and then one setting after the other: a look between the
/// two does not turn the second back on.
#[cfg(feature = "online")]
#[test]
fn a_switch_that_did_not_change_in_the_store_is_not_turned_back_on() {
    use pacer_reports::consent::Consent;
    let place = Place::new();
    let folder = place.here().data.join("reports");
    let copy = || fs::read_to_string(folder.join("switches.json")).unwrap();
    let mut keeping = place.keeping();
    place.look(&mut keeping);
    fs::create_dir_all(&folder).unwrap();
    Consent::NONE.write(&folder).unwrap();
    place.set(SettingName::TelemetryCrashes, Some(json!(false)));
    place.look(&mut keeping);
    assert_eq!(copy(), r#"{"crashes":false,"usage":false}"#);
    place.set(SettingName::TelemetryUsage, Some(json!(false)));
    place.look(&mut keeping);
    assert_eq!(copy(), r#"{"crashes":false,"usage":false}"#);
    // Turned on in the store, as from another computer, it is on.
    place.set(SettingName::TelemetryUsage, Some(json!(true)));
    place.look(&mut keeping);
    assert_eq!(copy(), r#"{"crashes":false,"usage":true}"#);
}

/// The page's example of the file is one that Pacer reads whole.
#[test]
fn the_example_of_the_file_on_the_page_is_read_whole() {
    let page = include_str!("../../../../docs/settings.md");
    let (_, rest) = page.split_once("```toml\n").unwrap();
    let (example, _) = rest.split_once("```").unwrap();
    let found = form::read(example, HERE).unwrap();
    assert_eq!(found.problems, vec![]);
    assert_eq!(found.values.len(), 5);
    let place = Place::new();
    place.write(example);
    let (shown, times) = place.look(&mut place.keeping());
    assert_eq!((shown.problems, times), (vec![], 1));
    assert_eq!(place.text(), example);
}
