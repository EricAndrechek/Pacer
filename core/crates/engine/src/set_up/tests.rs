use pacer_domain::WriterId;
use pacer_domain::price::PriceFile;
use pacer_ports::{Batch, WriterRole};
use serde_json::{Value, json};

use super::*;
use crate::testing::{HOUR, Machine, NOON, request};
use crate::{Engine, NEVER, Rules};

const TODAY: Day = Day(20_805);
/// What each request costs: ten tokens in and five out.
const EACH: i64 = 40_000;
const PRICES: &str = r#"{"schema":1,"asOf":"2099-01-01","records":[{"model":"model-a",
    "effectiveFrom":"2026-01-01","perMTok":{"input":2,"output":4,"cacheRead":1,
    "cacheWrite5m":1,"cacheWrite1h":1}}]}"#;

const ACME: &str = "git:git.example/acme/app";
const SITE: &str = "git:git.example/acme/site";
const GLOBEX: &str = "git:git.example/globex/app";
const DESKTOP: &str = "/Users/sam/Library/Application Support/Claude/local-agent-mode-sessions";

struct World {
    machine: Machine,
    rules: Rules,
}

impl World {
    /// Three repositories, one of them twice, a folder that is in none, and what an agent of
    /// Claude Desktop did.
    fn new() -> Self {
        let mut machine = Machine::new();
        for (folder, origin) in [
            ("/w/acme/app", Some("git@git.example:acme/app.git")),
            ("/old/app", Some("git@git.example:acme/app.git")),
            ("/w/acme/site", Some("git@git.example:acme/site.git")),
            ("/w/globex/app", Some("git@git.example:globex/app.git")),
            ("/w/notes", None),
        ] {
            machine.disk.put(folder, origin);
        }
        let day = 24 * HOUR;
        let agents = format!("{DESKTOP}/a/b/local_c/outputs");
        machine.agent_did(&[&[
            request("r1", NOON, "model-a", "/w/acme/app"),
            request("r2", NOON - day, "model-a", "/old/app"),
            request("r3", NOON - 6 * day, "model-a", "/w/acme/app"),
            request("r4", NOON - 7 * day, "model-a", "/w/acme/app"),
            request("r5", NOON, "model-a", "/w/acme/site"),
            request("r6", NOON - 2 * day, "model-a", "/w/globex/app"),
            request("r7", NOON, "model-a", "/w/notes"),
            request("r8", NOON, "model-a", &agents),
        ]]);
        let rules = Rules::new(&PriceFile::read(PRICES).unwrap());
        let world = Self { machine, rules };
        let fresh = world.engine().catch_up(&world.machine.work(), &mut |_| {});
        assert_eq!(fresh.folders_left, 0);
        world
    }

    fn engine(&self) -> Engine<'_> {
        let Machine {
            store, clock, disk, ..
        } = &self.machine;
        Engine::new(store, &self.rules, clock.as_ref(), disk)
    }

    fn say(&self, name: SettingName, value: Value) {
        let (role, no_time) = (WriterRole::Command, std::time::Duration::ZERO);
        let engine = self.engine();
        engine
            .change(&name, Some(&value), role, no_time, &NEVER)
            .unwrap();
    }

    fn take_back(&self, name: SettingName) {
        let (role, no_time) = (WriterRole::Command, std::time::Duration::ZERO);
        let engine = self.engine();
        engine.change(&name, None, role, no_time, &NEVER).unwrap();
    }

    /// `project` is part of `other`, or they stay two.
    fn pair(&self, project: &str, other: &str, one: bool) {
        let name = SettingName::ProjectPair(ProjectId::new(project), ProjectId::new(other));
        self.say(
            name,
            json!({ "project": project, "other": other, "one": one }),
        );
    }

    /// What an import brought of a project that nobody chose a colour for.
    fn import_seed(&self, project: &str, seed: &str) {
        let here = self.machine.store.id().clone();
        let change = color(project).change(Some(json!({ "seed": seed })), UtcMs(0), here);
        let batch = Batch {
            settings: vec![change],
            ..Batch::default()
        };
        let mut ledger = self.machine.store.writer(WriterRole::Command).unwrap();
        ledger.apply(batch, &self.rules).unwrap();
    }

    fn seed(&self, project: &str) -> Option<String> {
        let (set_up, known) = (self.set_up(), self.known());
        let seed = set_up.color_seed(&known, &ProjectId::new(project));
        seed.map(str::to_owned)
    }

    fn known(&self) -> KnownProjects {
        KnownProjects::read(&self.machine.store).unwrap()
    }

    fn set_up(&self) -> SetUp {
        SetUp::read(&self.machine.store).unwrap()
    }

    fn color(&self, project: &str) -> Option<String> {
        let (set_up, known) = (self.set_up(), self.known());
        let color = set_up.color(&known, &ProjectId::new(project));
        color.map(str::to_owned)
    }

    /// Project, today and in the week, in requests.
    fn budgets(&self) -> Vec<(String, i64, i64)> {
        let known = self.known();
        let set_up = self.set_up();
        let used = set_up.budgets(&self.machine.store, &known, &Zone::utc(), TODAY);
        let used = used.unwrap().into_iter();
        used.map(|it| (it.project.to_string(), it.today.0 / EACH, it.week.0 / EACH))
            .collect()
    }

    /// What is in each collection, by name.
    fn collections(&self) -> Vec<(String, Vec<String>)> {
        let held = self.set_up().collections(&self.known()).into_iter();
        held.map(|it| {
            let projects = it.projects.iter().map(ProjectId::to_string).collect();
            (it.is.name, projects)
        })
        .collect()
    }

    /// A folder here that is in no repository.
    fn folder(&self, path: &str) -> String {
        format!("folder:{}:{path}", self.machine.store.id())
    }
}

fn color(project: &str) -> SettingName {
    SettingName::ProjectColor(ProjectId::new(project))
}

fn budget(project: &str) -> SettingName {
    SettingName::ProjectBudget(ProjectId::new(project))
}

fn collection(id: &str) -> SettingName {
    SettingName::Collection(id.to_owned())
}

#[test]
fn two_projects_are_one_once_somebody_says_so_and_two_again() {
    let world = World::new();
    let names = |known: KnownProjects| known.projects.all().len();
    assert_eq!(names(world.known()), 5);
    world.pair(ACME, GLOBEX, true);
    let known = world.known();
    assert_eq!(known.shown(&ProjectId::new(ACME)), GLOBEX);
    // Where it is, and not where what was joined with it is.
    assert_eq!(known.folder(GLOBEX), Some("/w/globex/app"));
    assert_eq!(names(known), 4);
    world.pair(ACME, GLOBEX, false);
    assert_eq!(names(world.known()), 5);
}

#[test]
fn a_color_is_of_the_name_that_is_shown_or_else_the_last_one_said() {
    let world = World::new();
    assert_eq!(world.color(ACME), None);
    let notes = world.folder("/w/notes");
    world.say(color(&notes), json!({ "hex": "#000001" }));
    world.say(color(GLOBEX), json!({ "hex": "#000002" }));
    world.pair(&notes, ACME, true);
    world.pair(GLOBEX, ACME, true);
    assert_eq!(world.color(ACME).as_deref(), Some("#000002"));
    world.say(color(&notes), json!({ "hex": "#000003" }));
    assert_eq!(world.color(ACME).as_deref(), Some("#000003"));
    world.say(color(ACME), json!({ "hex": "#000004" }));
    world.say(color(&notes), json!({ "hex": "#000005" }));
    assert_eq!(world.color(ACME).as_deref(), Some("#000004"));
    // Said of it too: that it has none.
    world.take_back(color(ACME));
    assert_eq!(world.color(ACME), None);
}

#[test]
fn a_seed_is_no_color_and_is_in_the_way_of_none() {
    const ONE: &str = "00000000000000a1";
    const OTHER: &str = "00000000000000b2";
    let world = World::new();
    world.import_seed(ACME, ONE);
    world.import_seed(GLOBEX, OTHER);
    assert_eq!(
        (world.color(ACME), world.seed(ACME)),
        (None, Some(ONE.into()))
    );
    assert_eq!(world.seed(SITE), None);

    world.say(color(GLOBEX), json!({ "hex": "#000001" }));
    assert_eq!(world.color(GLOBEX).as_deref(), Some("#000001"));
    assert_eq!(world.seed(GLOBEX).as_deref(), Some(OTHER));
    // It has the colour that somebody chose for what is part of it now, and its own seed.
    world.pair(GLOBEX, ACME, true);
    assert_eq!(world.color(ACME).as_deref(), Some("#000001"));
    assert_eq!(world.seed(ACME).as_deref(), Some(ONE));
    // Until somebody says of it that it has none.
    world.machine.clock.set(UtcMs(NOON + 1000));
    world.take_back(color(ACME));
    assert_eq!(world.color(ACME), None);
    assert_eq!(world.seed(ACME).as_deref(), Some(ONE));

    world.import_seed(SITE, ONE);
    world.pair(SITE, &world.folder("/w/notes"), true);
    assert_eq!(world.seed(&world.folder("/w/notes")).as_deref(), Some(ONE));
}

#[test]
fn a_budget_is_used_by_every_name_of_the_project() {
    let world = World::new();
    assert_eq!(world.budgets(), []);
    world.say(budget(ACME), json!({ "day_usd": 1, "week_usd": 5 }));
    // Today, and from the sixth day before today on. The seventh is in no week.
    assert_eq!(world.budgets(), [(ACME.to_owned(), 1, 3)]);

    world.say(budget(GLOBEX), json!({ "day_usd": 2 }));
    let two = [(ACME.to_owned(), 1, 3), (GLOBEX.to_owned(), 0, 1)];
    assert_eq!(world.budgets(), two);
    world.pair(GLOBEX, ACME, true);
    assert_eq!(world.budgets(), [(ACME.to_owned(), 1, 4)]);
    world.take_back(budget(ACME));
    assert_eq!(world.budgets(), []);
}

#[test]
fn a_collection_has_its_own_projects_and_those_of_its_folders_and_of_others() {
    let world = World::new();
    world.say(
        collection("a"),
        json!({ "name": "All", "order": 2, "inside": ["b", "gone"], "projects": [GLOBEX] }),
    );
    world.say(
        collection("b"),
        json!({ "name": "Acme", "order": 1, "except": [SITE] }),
    );
    let folders = SettingName::CollectionFolders("b".to_owned());
    world.say(folders.clone(), json!({ "folders": ["/w/acme"] }));
    let held = |name: &str, projects: &[&str]| {
        let projects = projects.iter().map(|it| (*it).to_owned()).collect();
        (name.to_owned(), projects)
    };
    // The largest order first.
    assert_eq!(
        world.collections(),
        [held("All", &[ACME, GLOBEX]), held("Acme", &[ACME])]
    );
    // Any copy of it will do, and a pattern.
    world.say(folders.clone(), json!({ "folders": ["/old", "/w/*/app"] }));
    let acme = held("Acme", &[ACME, GLOBEX]);
    assert_eq!(world.collections(), [held("All", &[ACME, GLOBEX]), acme]);

    world.take_back(folders);
    assert_eq!(
        world.collections(),
        [held("All", &[GLOBEX]), held("Acme", &[])]
    );
    // One that is joined is there as what it is shown as.
    world.pair(GLOBEX, SITE, true);
    assert_eq!(
        world.collections(),
        [held("All", &[SITE]), held("Acme", &[])]
    );
}

#[test]
fn collections_are_listed_the_newest_first() {
    let world = World::new();
    // The app gives a new one an order larger than any; one without is 0.
    for (id, name, order) in [
        ("a", "beta", Some(1)),
        ("b", "Alpha", Some(1)),
        ("c", "Old", None),
    ] {
        let value = match order {
            Some(order) => json!({ "name": name, "order": order }),
            None => json!({ "name": name }),
        };
        world.say(collection(id), value);
    }
    world.say(collection("d"), json!({ "name": "New", "order": 2 }));
    let names: Vec<_> = world
        .collections()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    // Of one order, by name whatever its case.
    assert_eq!(names, ["New", "Alpha", "beta", "Old"]);
}

#[test]
fn collections_inside_each_other_end() {
    let world = World::new();
    let notes = world.folder("/w/notes");
    world.say(
        collection("a"),
        json!({ "name": "A", "inside": ["b"], "projects": [ACME], "except": [notes] }),
    );
    world.say(
        collection("b"),
        json!({ "name": "B", "inside": ["c"], "projects": [SITE] }),
    );
    world.say(
        collection("c"),
        json!({ "name": "C", "inside": ["a", "c"], "projects": [GLOBEX, notes] }),
    );
    let all = world.collections();
    let sizes: Vec<_> = all.iter().map(|(_, projects)| projects.len()).collect();
    // The exception is of the first alone. The others have it from the last.
    assert_eq!(sizes, [3, 4, 4]);
}

/// They are one project that is in no folder.
#[test]
fn what_claude_desktop_did_can_be_joined_colored_and_collected() {
    let world = World::new();
    let agents = world.folder("Claude Desktop (agent)");
    assert!(world.known().has(&agents));
    world.say(color(&agents), json!({ "hex": "#abcdef" }));
    assert_eq!(world.color(&agents).as_deref(), Some("#abcdef"));
    world.say(budget(&agents), json!({ "week_usd": 5 }));
    assert_eq!(world.budgets(), [(agents.clone(), 1, 1)]);
    world.say(
        collection("a"),
        json!({ "name": "A", "projects": [agents] }),
    );
    let everything = SettingName::CollectionFolders("b".to_owned());
    world.say(everything, json!({ "folders": ["/"] }));
    world.say(collection("b"), json!({ "name": "B" }));
    let all = world.collections();
    assert_eq!(all[0].1, std::slice::from_ref(&agents));
    assert_eq!(all[1].1.len(), 4);
    assert!(!all[1].1.contains(&agents));

    world.pair(&agents, ACME, true);
    assert!(!world.known().has(&agents));
    assert_eq!(world.collections()[0].1, [ACME]);
    assert_eq!(world.known().folder(ACME), Some("/old/app"));
}

#[test]
fn what_another_computer_or_a_newer_pacer_said_is_not_for_here() {
    let world = World::new();
    let mut ledger = world.machine.store.writer(WriterRole::Command).unwrap();
    let folders = SettingName::CollectionFolders("a".to_owned());
    let theirs = folders.change(
        Some(json!({ "folders": ["/w"] })),
        UtcMs(NOON),
        WriterId::new("w9"),
    );
    let here = world.machine.store.id().clone();
    let name = collection("a").change(
        Some(json!({ "name": "A", "order": "first" })),
        UtcMs(NOON),
        here.clone(),
    );
    let mut unknown = name.clone();
    unknown.key = "collection.icon/a".to_owned();
    let of_a_project = color(ACME).change(Some(json!({ "oklch": [1] })), UtcMs(NOON), here);
    let batch = pacer_ports::Batch {
        settings: vec![theirs, name, unknown, of_a_project],
        ..pacer_ports::Batch::default()
    };
    ledger.apply(batch, &world.rules).unwrap();
    drop(ledger);
    assert_eq!(settings_here(&world.machine.store).unwrap().len(), 2);
    assert_eq!(world.collections(), []);
    assert_eq!(world.color(ACME), None);
}

#[test]
fn a_project_has_the_state_that_its_folder_was_in_last() {
    let world = World::new();
    let notes = world.folder("/w/notes");
    let states = || {
        let known = world.known();
        let word = |id: &str| known.state(id).map(|state| state.as_str().to_owned());
        [ACME, GLOBEX, &notes].map(|id| word(id).unwrap_or_default())
    };
    assert_eq!(states(), ["repository", "repository", "plain"]);
    let disk = &world.machine.disk;
    disk.there.lock().unwrap().remove("/w/globex/app");
    disk.there.lock().unwrap().remove("/w/notes");
    world.machine.later(25 * HOUR);
    world.engine().catch_up(&world.machine.work(), &mut |_| {});
    assert_eq!(states(), ["repository", "gone", "gone"]);
    // In many folders, so in none.
    let agents = world
        .known()
        .projects
        .all()
        .keys()
        .find(|it| it.is_of_agents())
        .cloned();
    assert_eq!(world.known().state(agents.unwrap().as_str()), None);
}
