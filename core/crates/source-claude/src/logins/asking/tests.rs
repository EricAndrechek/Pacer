mod clock;
mod days;
mod ends;
mod keychain;
mod renewed;
mod tokens;
mod whose;
mod world;

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

use pacer_domain::{Evidence, Fact, UtcMs};
use pacer_ports::{NetworkError, Reply};

use super::super::file::tests::{TOKEN, login};
use super::super::kept::{Last, Outcome};
use super::super::switcher::tests::{ROSTER_TEXT, SECOND};
use world::*;

use super::hindrance::Hindrance;

/// What [`TOKEN`] is once it was renewed.
const THIRD_TOKEN: &str = "sk-ant-oat01-MARKER-renewed";
const ULTRA: &str = r#","subscriptionType":"max","rateLimitTier":"default_claude_max_20x""#;

#[test]
fn the_login_is_asked_about_at_once_and_then_as_often_as_is_allowed() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, ULTRA);
    world.clock.set(UtcMs(NOW + 60 * SECOND_MS));
    let facts = world.round();
    let expected = (
        String::new(),
        "anthropic/acme".into(),
        60,
        Evidence::LoginFile,
        "Ultra".into(),
    );
    assert_eq!(links(&facts, world.now()), [expected]);
    let read = ("usage-endpoint".to_owned(), "anthropic/acme".to_owned());
    assert_eq!(accounts_read(&facts), [read]);
    assert_eq!(facts.len(), 1 + 4);

    // Every five minutes, also while nobody works here: then somebody waits elsewhere, or
    // for a limit to be reset, and hears of it at once.
    assert_eq!(world.server.asked().len(), 1);
    assert_eq!(world.times(16 * MINUTE), [300, 600, 900]);
    assert_eq!(world.times(3 * HOUR).len(), 36);
    // The same account and plan again are no news.
    assert_eq!(links(&world.facts, world.now()).len(), 1);
    assert!(world.says.is_empty(), "{:?}", world.says);
}

#[test]
fn another_plan_counts_from_when_it_is_heard_of_and_no_word_of_it_changes_nothing() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    let mut plans = vec![];
    let max = r#","subscriptionType":"max","rateLimitTier":"default_claude_max_5x""#;
    for more in [max, ULTRA, "", ULTRA] {
        world.sign_in(TOKEN, more);
        let facts = world.round();
        let told = links(&facts, world.now()).into_iter();
        plans.push(
            told.map(|link| (link.1, link.2, link.4))
                .collect::<Vec<_>>(),
        );
        world.run(HOUR);
    }
    let of = |plan: &str| ("anthropic/acme".to_owned(), 0, plan.to_owned());
    assert_eq!(plans, [vec![of("Max")], vec![of("Ultra")], vec![], vec![]]);
    assert_eq!(links(&world.facts, world.now()).len(), 2);
}

#[test]
fn a_daemon_started_again_and_again_asks_no_sooner() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, "");
    let mut asked = vec![];
    for _ in 0..40 {
        world.restart();
        let start = world.now().0 - NOW;
        asked.extend(
            world
                .times(20 * SECOND_MS)
                .iter()
                .map(|at| at + start / SECOND_MS),
        );
    }
    assert_eq!(asked, [0, 300, 600]);
    assert_eq!(links(&world.facts, world.now()).len(), 1);
    // Without what it had written down it asks, and tells nothing twice.
    fs::write(world.home.path().join("data/asked.json"), "{\"tok").unwrap();
    world.restart();
    world.round();
    assert_eq!(links(&world.facts, world.now()).len(), 1);
}

#[test]
fn a_login_that_cannot_be_used_is_said_once_and_never_asked_with() {
    let file = ".claude/.credentials.json";
    let says = |put: &dyn Fn(&World)| {
        let mut world = World::new();
        world.server.is_of(TOKEN, "acme");
        put(&world);
        assert!(world.run(3 * HOUR).is_empty());
        assert_eq!(world.says.len(), 1, "{:?}", world.says);
        world.says.remove(0)
    };
    assert!(says(&|_| {}).contains("not asked"));
    let sealed = says(&|world| world.put(".claude/.credentials.json.sealed", "{}"));
    assert!(sealed.contains("encrypted"), "{sealed}");
    let broken = says(&|world| world.put(file, &login(TOKEN, "")[..50]));
    assert!(broken.contains("form"), "{broken}");
    let folder = says(&|world| {
        world.home.folder(file);
    });
    assert!(folder.contains("no file"), "{folder}");
    let for_requests = says(&|world| {
        let text = login(TOKEN, "").replace("\"user:profile\"", "\"user:x\"");
        world.put(file, &text);
    });
    assert!(for_requests.contains("setup-token"), "{for_requests}");
    let ended = says(&|world| {
        world.put(
            file,
            &login(TOKEN, "").replace("1797600000000", "1797595200000"),
        );
    });
    assert!(ended.contains("ended"), "{ended}");
}

#[test]
fn a_file_that_changes_is_followed() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.sign_in(TOKEN, "");
    assert_eq!(world.times(MINUTE), [0]);
    // Half written at one look and whole at the next, with the same length and time.
    let whole = login(SECOND, "").replace("1797600000000", "1897600000000");
    let half = " ".repeat(whole.len());
    world.put(".claude/.credentials.json", &half);
    assert!(world.run(5 * SECOND_MS).is_empty());
    let path = world.home.file(".claude/.credentials.json", &whole);
    let at = UNIX_EPOCH + Duration::from_millis(world.now().0 as u64 - 5000);
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
    let began = world.now();
    assert_eq!(world.run(MINUTE), [(0, SECOND.to_owned())]);
    assert!(world.says.is_empty(), "{:?}", world.says);
    // Whoever worked since the file changed worked for the new one. Of the seconds between
    // the last look at the first and that, nobody knows.
    let told = links(&world.facts, began);
    let told: Vec<_> = told.iter().map(|it| (it.1.as_str(), it.2)).collect();
    let expected = [("anthropic/acme", 65), ("", 9), ("anthropic/globex", 5)];
    assert_eq!(told, expected);

    // Signed out, and in again with the first, which was asked with lately.
    fs::remove_file(world.home.path().join(".claude/.credentials.json")).unwrap();
    assert!(world.run(MINUTE).is_empty());
    assert_eq!(world.says.len(), 1);
    world.sign_in(TOKEN, "");
    let back = world.now();
    assert_eq!(world.run(5 * MINUTE).len(), 1);
    let told = links(&world.facts, back);
    // Known without asking, as the server said it before.
    let told: Vec<_> = told[3..].iter().map(|it| (it.1.as_str(), it.2)).collect();
    assert_eq!(told, [("", 64), ("anthropic/acme", 0)]);
}

#[test]
fn refusals_are_waited_out_and_a_token_that_is_over_is_left_alone() {
    let mut world = World::new();
    world.server.refuses(TOKEN, 429);
    world.sign_in(TOKEN, "");
    assert_eq!(world.times(90 * MINUTE), [0, 300, 900, 2100, 4500]);
    assert_eq!(world.says.len(), 1, "{:?}", world.says);
    world.server.is_of(TOKEN, "acme");
    assert_eq!(world.times(HOUR).first(), Some(&2700));

    world.server.refuses(TOKEN, 401);
    world.sign_in(TOKEN, "");
    world.says.clear();
    assert_eq!(world.run(20 * HOUR).len(), 1);
    assert!(world.says[0].contains("not accepted"), "{:?}", world.says);
    world.restart();
    assert!(world.run(HOUR).is_empty());
    world.server.is_of(SECOND, "acme");
    world.sign_in(SECOND, "");
    assert_eq!(world.run(MINUTE), [(0, SECOND.to_owned())]);

    // Nobody there: again every five minutes, as nobody is bothered.
    world.server.says(SECOND, Err(NetworkError::Unreachable));
    let gaps = world.times(HOUR);
    assert!(
        gaps.windows(2).all(|two| two[1] - two[0] == 300),
        "{gaps:?}"
    );
    // An organization that does not allow it.
    world.server.refuses(SECOND, 403);
    world.sign_in(SECOND, "");
    let asked = world.times(7 * HOUR);
    assert!(asked.len() <= 8, "{asked:?}");
    let odd = Reply {
        status: 200,
        body: b"<html>".into(),
        ..Reply::default()
    };
    world.server.says(SECOND, Ok(odd));
    world.run(HOUR);
    assert!(!accounts_read(&world.facts).is_empty());
}

/// For `pacer online` and `pacer doctor`, which ask nobody themselves.
#[test]
fn what_came_of_the_last_question_is_kept_in_a_word() {
    let mut world = World::new();
    world.sign_in(TOKEN, "");
    let file = world.home.path().join("data/asked.json");
    let last = |world: &World| {
        let seen = super::super::logins(&world.asking.files.places, false, &file, world.now());
        seen.iter().find_map(|login| login.last)
    };
    assert_eq!(last(&world), None);
    let odd = Reply {
        status: 200,
        body: b"<html>MARKER".into(),
        ..Reply::default()
    };
    let refusal = |status| {
        Ok(Reply {
            status,
            ..odd.clone()
        })
    };
    for (reply, outcome, word) in [
        (
            Err(NetworkError::Unreachable),
            Outcome::NoNetwork,
            "no_network",
        ),
        (
            Err(NetworkError::NotSecure),
            Outcome::NoNetwork,
            "no_network",
        ),
        (Ok(odd.clone()), Outcome::NotUnderstood, "not_understood"),
        (refusal(403), Outcome::Refused, "refused"),
        (refusal(503), Outcome::Refused, "refused"),
        (refusal(429), Outcome::TooOften, "too_often"),
        (refusal(401), Outcome::SignedOut, "signed_out"),
    ] {
        world.server.says(TOKEN, reply);
        world.asking.kept.tokens.clear();
        assert_eq!(world.times(MINUTE), [0], "{word}");
        let at = UtcMs(world.now().0 - MINUTE);
        assert_eq!(last(&world), Some(Last { outcome, at }));
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains(&format!("\"{word}\"")), "{text}");
        assert!(!text.contains("MARKER") && !text.contains("http"), "{text}");
    }
    world.asking.kept.tokens.clear();
    world.server.is_of(TOKEN, "acme");
    world.round();
    assert_eq!(last(&world).unwrap().outcome, Outcome::Answered);
    // Not with another token, which nobody was asked with yet.
    world.sign_in(SECOND, "");
    assert_eq!(last(&world), None);
}

/// For whoever wonders why the last reading is old.
#[test]
fn what_keeps_the_server_from_saying_it_is_known() {
    let mut world = World::new();
    let of = |world: &World, name: Option<&str>| {
        let name = name.map(|name| pacer_domain::AccountId::in_realm("anthropic", name));
        world.asking.hindrances(world.now()).get(&name).copied()
    };
    world.round();
    assert!(world.asking.hindrances(world.now()).is_empty());

    // Whose it is nobody knows until the server says it.
    world.sign_in(TOKEN, "");
    world.server.says(TOKEN, Err(NetworkError::Unreachable));
    world.round();
    let again = Some(UtcMs(NOW + 5 * MINUTE));
    let unreached = Hindrance::Unanswered(Outcome::NoNetwork, again);
    assert_eq!(of(&world, None), Some(Some(unreached)));
    world.server.is_of(TOKEN, "acme");
    world.run(11 * MINUTE);
    assert_eq!(of(&world, None), None);
    assert_eq!(of(&world, Some("acme")), Some(None));

    world.server.refuses(TOKEN, 429);
    world.run(10 * MINUTE);
    let Some(Some(Hindrance::Unanswered(Outcome::TooOften, Some(next)))) = of(&world, Some("acme"))
    else {
        panic!("{:?}", of(&world, Some("acme")));
    };
    assert!(next > world.now());
    // With another login of the same account it can be asked.
    world.server.is_of(SECOND, "acme");
    world.put(".claude/.credentials.json", &login(SECOND, ""));
    world.clock.set(UtcMs(next.0 - MINUTE));
    world.round();
    assert_eq!(of(&world, Some("acme")), Some(None));
    world.clock.set(UtcMs(NOW + 100 * HOUR));
    assert_eq!(of(&world, Some("acme")), Some(Some(Hindrance::Ended)));
}

#[test]
fn parked_logins_are_asked_about_too_and_a_switch_is_followed() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    let swap = |file: &str| format!(".local/share/claude-swap/{file}");
    world.put(&swap("sequence.json"), ROSTER_TEXT);
    world.park(1, "one@acme.example", TOKEN, ULTRA);
    world.park(
        2,
        "two@globex.example",
        SECOND,
        r#","subscriptionType":"team""#,
    );
    world.sign_in(TOKEN, ULTRA);
    let log = "2026-12-01 08:00:00,001 - INFO - Switched from account 2 to 1\n";
    world.put(&swap("claude-swap.log"), log);
    // The files alone say whose all of them are, and who was in use before.
    world.is_online = false;
    let facts = world.round();
    let day = (NOW - 1_796_112_000_001) / SECOND_MS;
    let [acme, globex] = ["anthropic/acme", "anthropic/globex"].map(str::to_owned);
    let (first, second) = ("claude-swap/1".to_owned(), "claude-swap/2".to_owned());
    let expected = [
        (
            String::new(),
            acme.clone(),
            day,
            Evidence::Switcher,
            "Ultra".to_owned(),
        ),
        (
            first,
            acme.clone(),
            0,
            Evidence::LoginFile,
            "Ultra".to_owned(),
        ),
        (
            second,
            globex.clone(),
            0,
            Evidence::LoginFile,
            "Team".to_owned(),
        ),
    ];
    assert_eq!(links(&facts, world.now()), expected);
    let name = facts.iter().find_map(|fact| match fact {
        Fact::Account(link) => link.name.clone(),
        _ => None,
    });
    assert_eq!(name.as_deref(), Some("Acme"));

    // One question at a time, the one in use first, and no token twice.
    world.is_online = true;
    let asked = world.run(MINUTE);
    assert_eq!(asked, [(0, TOKEN.to_owned()), (5, SECOND.to_owned())]);
    let read: BTreeSet<_> = accounts_read(&world.facts)
        .into_iter()
        .map(|it| it.1)
        .collect();
    assert_eq!(read, [acme.clone(), globex.clone()].into());
    assert_eq!(links(&world.facts, world.now()).len(), 3);

    // It switches: first the login, then its log.
    world.sign_in(SECOND, r#","subscriptionType":"team""#);
    let switched = world.now();
    world.clock.set(UtcMs(switched.0 + 5 * SECOND_MS));
    let facts = world.round();
    let told = links(&facts, world.now());
    let nobody = (
        String::new(),
        String::new(),
        9,
        Evidence::LoginFile,
        String::new(),
    );
    let new = (
        String::new(),
        globex.clone(),
        5,
        Evidence::LoginFile,
        "Team".into(),
    );
    assert_eq!(told, [nobody, new]);
    let line = "2026-12-18 12:01:01,000 - INFO - Switched from account 1 to 2\n";
    world.put(&swap("claude-swap.log"), &format!("{log}{line}"));
    let facts = world.round();
    let told = links(&facts, world.now());
    assert_eq!(
        told,
        [(String::new(), globex, 4, Evidence::Switcher, "Team".into())]
    );
    // Told once, also after a restart and in another zone.
    world.restart();
    world.round();
    assert_eq!(links(&world.facts, world.now()).len(), 6);
    assert!(world.says.is_empty(), "{:?}", world.says);
}

/// On a Mac it keeps a short login in a keychain item of its own, which nobody else reads.
/// [`TOKEN`] is acme's, number 1, and [`SECOND`] globex's, number 2.
struct Elsewhere {
    world: World,
    log: String,
}

impl Elsewhere {
    /// Globex is signed in, whose copy can be read.
    fn new() -> Self {
        let world = World::with_keychain();
        // Nobody hears from the server whose they are, as while the switcher asks with the one
        // in use all the time.
        for token in [TOKEN, SECOND, THIRD_TOKEN] {
            world.server.refuses(token, 429);
        }
        let log = String::new();
        let mut new = Self { world, log };
        new.active(2);
        new.world.park(2, "two@globex.example", SECOND, "");
        new.world.sign_in(SECOND, &whose::sign_in_number(1));
        new.world.round();
        new
    }

    /// The account in use, as the switcher has it.
    fn active(&self, number: u64) {
        let roster = ROSTER_TEXT.replace(
            "\"activeAccountNumber\": 1",
            &format!("\"activeAccountNumber\": {number}"),
        );
        self.put("sequence.json", &roster);
    }

    fn put(&self, file: &str, text: &str) {
        self.world
            .put(&format!(".local/share/claude-swap/{file}"), text);
    }

    /// So many milliseconds after the first look.
    fn at(&mut self, ms: i64) -> &mut Self {
        self.world.clock.set(UtcMs(NOW + ms));
        self
    }

    fn signs_in(&mut self, token: &str, nth: i64) {
        self.world.sign_in(token, &whose::sign_in_number(nth));
    }

    fn writes(&mut self, words: &str) {
        let ms = self.world.now().0 - NOW;
        let (seconds, ms) = (ms / 1000, ms % 1000);
        self.log += &format!("2026-12-18 12:00:{seconds:02},{ms:03} - INFO - {words}\n");
        self.put("claude-swap.log", &self.log);
    }

    /// Of whom the computer was told to be, by the time since when.
    fn told(&mut self) -> Vec<(String, Evidence)> {
        self.world.round();
        let mut told = links(&self.world.facts, self.world.now());
        told.retain(|link| link.0.is_empty());
        told.sort_by_key(|link| std::cmp::Reverse(link.2));
        let told = told.into_iter().map(|link| (link.1, link.3));
        told.collect()
    }

    /// Who it is now.
    fn is(&mut self) -> String {
        let last = self.told().pop().unwrap();
        last.0.trim_start_matches("anthropic/").to_owned()
    }
}

#[test]
fn a_switch_is_followed_where_the_switcher_has_its_copy_elsewhere() {
    let globex = ("anthropic/globex".to_owned(), Evidence::LoginFile);
    let acme = ("anthropic/acme".to_owned(), Evidence::Switcher);
    // The keychain says the second, so that the login seems to come after the line.
    for login in [3_200, 2_900] {
        let mut it = Elsewhere::new();
        it.at(login).signs_in(TOKEN, 2);
        it.active(1);
        it.at(3_764).writes("Switched from account 2 to 1");
        let told = [globex.clone(), acme.clone()];
        assert_eq!(it.at(5_000).told(), told, "{login}");
        // Renewed, and by another daemon: still that one's.
        it.at(7 * HOUR).signs_in(THIRD_TOKEN, 2);
        it.world.restart();
        assert_eq!(it.told(), told, "{login}");
    }
}

#[test]
fn one_that_the_switcher_did_not_put_there_is_not_taken_for_its() {
    let of = |login: i64, token, active: u64| {
        let mut it = Elsewhere::new();
        it.at(3_000).signs_in(TOKEN, 2);
        it.active(1);
        it.at(3_764).writes("Switched from account 2 to 1");
        it.at(login).signs_in(token, 3);
        it.active(active);
        it.at(login.max(3_764) + 1_000).is()
    };
    // Somebody signed in right after it, or a minute.
    assert_eq!(of(5_000, THIRD_TOKEN, 1), "");
    assert_eq!(of(50_000, THIRD_TOKEN, 1), "");
    // The switcher has another for the one in use.
    assert_eq!(of(3_900, THIRD_TOKEN, 2), "");
    // Its own copy names another.
    assert_eq!(of(3_900, SECOND, 1), "globex");
}

/// Line after line, whoever looks in between.
#[test]
fn two_switches_within_seconds_end_with_the_last() {
    let mut it = Elsewhere::new();
    it.at(900).signs_in(TOKEN, 2);
    it.active(1);
    it.at(1_000).writes("Switched from account 2 to 1");
    assert_eq!(it.at(2_000).is(), "acme");
    // No copy of the other one can be read either.
    let copy = ".local/share/claude-swap/credentials/.creds-2-two@globex.example.enc";
    std::fs::remove_file(it.world.home.path().join(copy)).unwrap();
    it.at(5_850).signs_in(THIRD_TOKEN, 3);
    it.active(2);
    it.at(5_900).told();
    it.at(6_100).writes("Switched from account 1 to 2");
    assert_eq!(it.at(7_000).is(), "globex");
}

#[test]
fn an_activated_account_is_the_one_in_use() {
    let mut it = Elsewhere::new();
    it.at(3_000).signs_in(TOKEN, 2);
    it.active(1);
    it.at(3_764).writes("Switched from account 2 to 1");
    assert_eq!(it.at(5_000).is(), "acme");
    // Somebody signed in anew to the same one.
    it.at(20_000).signs_in(THIRD_TOKEN, 3);
    it.at(20_100)
        .writes("Activated account 1 (forced, backup of current login skipped)");
    assert_eq!(it.at(21_000).is(), "acme");
    // To the other one, whatever was there.
    it.at(23_000).signs_in(SECOND, 1);
    it.active(2);
    it.at(23_100)
        .writes("Activated account 2 (no prior live account)");
    assert_eq!(it.at(24_000).is(), "globex");
}

/// Somebody signs in to an account that the switcher does not have, while nobody looks. It says
/// so, by not saying from which account it goes.
#[test]
fn an_activated_account_says_that_somebody_else_was_there() {
    for (words, is_known) in [
        ("Switched from account 1 to 2", true),
        ("Activated account 2 (no prior live account)", false),
    ] {
        let mut it = Elsewhere::new();
        it.at(3_000).signs_in(TOKEN, 2);
        it.active(1);
        it.at(3_764).writes("Switched from account 2 to 1");
        assert_eq!(it.at(5_000).is(), "acme");
        it.at(50_000).signs_in(SECOND, 1);
        it.active(2);
        it.at(50_100).writes(words);
        it.at(55_000).world.restart();
        let told = it.told().into_iter().map(|(account, _)| account);
        let mut all = vec!["anthropic/globex", "anthropic/acme", "", "anthropic/globex"];
        if is_known {
            all.remove(2);
        }
        assert_eq!(told.collect::<Vec<_>>(), all, "{words}");
    }
}

/// As it was kept by a version that did not know this rule: the line was told of, and then
/// that nobody knows whose the login is.
#[test]
fn a_login_that_was_nobodys_is_named_later() {
    for is_renewed in [false, true] {
        let mut it = Elsewhere::new();
        it.at(3_200).signs_in(TOKEN, 2);
        it.at(3_764).writes("Switched from account 2 to 1");
        // Which is what the switcher has of the one in use here.
        assert_eq!(it.at(5_000).is(), "");
        it.at(HOUR);
        if is_renewed {
            it.signs_in(THIRD_TOKEN, 2);
        }
        assert_eq!(it.at(HOUR + 1_000).is(), "");
        it.active(1);
        it.world.restart();
        assert_eq!(it.is(), "acme", "{is_renewed}");
    }
}

#[test]
fn two_tokens_of_one_account_take_turns() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "acme");
    world.sign_in(TOKEN, "");
    let other = login(SECOND, "").replace("1797600000000", "1897600000000");
    world.put(".config/claude/.credentials.json", &other);
    world.run(10 * MINUTE);
    let asked = world.run(HOUR);
    assert!(
        asked
            .windows(2)
            .all(|two| two[1].0 - two[0].0 == 150 && two[0].1 != two[1].1)
    );
    assert_eq!(asked.len(), 24);
    let told = links(&world.facts, world.now());
    let folder = world
        .home
        .path()
        .join(".config/claude")
        .display()
        .to_string();
    assert_eq!((told[0].0.as_str(), told[1].0.as_str()), ("", &*folder));
}

#[test]
fn what_the_switcher_asked_and_heard_counts() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.put(".local/share/claude-swap/sequence.json", ROSTER_TEXT);
    let usage = |at: i64, pct: i64| {
        let (at, next) = (at / 1000, (at + 10 * MINUTE) / 1000);
        format!(
            r#"{{"schemaVersion":2,"accounts":{{"1":{{"organizationUuid":"acme","fetchedAt":{at}.0,
            "lastAttemptAt":{at}.0,"nextPollAt":{next}.0,
            "lastGood":{{"five_hour":{{"pct":{pct}.0}}}}}}}}}}"#
        )
    };
    let cache = ".local/share/claude-swap/cache/usage.json";
    world.put(cache, &usage(NOW - MINUTE, 7));
    world.sign_in(TOKEN, "");
    // It asked a minute ago, with the login in use.
    let mut ours = vec![];
    let mut its = vec![-60];
    for round in 0..12 {
        for (after, _) in world.run(10 * MINUTE - MINUTE * i64::from(round == 0)) {
            ours.push(after + (world.now().0 - NOW) / 1000 - if round == 0 { 540 } else { 600 });
        }
        let now = world.now().0;
        its.push((now - NOW) / 1000);
        world.put(cache, &usage(now, 8 + round));
    }
    assert!(ours.len() >= 10, "{ours:?}");
    let apart = |one: &i64| its.iter().map(|it| (one - it).abs()).min().unwrap();
    assert!(
        ours.iter().map(apart).min().unwrap() >= 300,
        "{ours:?} {its:?}"
    );
    let swaps: Vec<_> = world
        .facts
        .iter()
        .filter_map(|fact| match fact {
            Fact::Limit(it) if it.source.as_str() == "claude-swap" => it.amount.fraction,
            _ => None,
        })
        .collect();
    // Each of its answers once.
    assert_eq!(swaps.len(), 12);
    assert_eq!(swaps[..3], [0.07, 0.08, 0.09]);
}

#[test]
fn the_token_is_in_nothing_that_comes_out() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, ULTRA);
    world.park(2, "two@globex.example", SECOND, "");
    world.put(".local/share/claude-swap/sequence.json", ROSTER_TEXT);
    world.run(HOUR);
    for status in [401, 403, 429, 500] {
        world.server.refuses(TOKEN, status);
        world.server.refuses(SECOND, status);
        world.run(3 * HOUR);
        world.sign_in(TOKEN, ULTRA);
    }
    let kept = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap();
    let file = world.home.path().join("data/asked.json");
    let seen = super::super::logins(&world.asking.files.places, false, &file, world.now());
    let facts = serde_json::to_string(&world.facts).unwrap();
    for text in [
        kept,
        format!("{seen:?}"),
        facts,
        format!("{:?}", world.facts),
        world.says.join("\n"),
        format!("{:?}", world.asking.kept),
    ] {
        assert!(text.len() > 10);
        assert!(!text.contains("MARKER"), "{text}");
        assert!(!text.contains("sk-ant"), "{text}");
    }
}
