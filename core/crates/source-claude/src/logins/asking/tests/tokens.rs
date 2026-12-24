//! The tokens that Pacer keeps: Claude Desktop's, earlier ones, and those added by hand.

use pacer_domain::{AccountId, WriterId};
use pacer_ports::testing::{MemoryKeychain, MemoryVault};
use pacer_ports::{PlatformError, Secret, Vault};

use super::*;
use crate::logins::asking::{Checked, Removed, Round, check};
use crate::logins::desktop::SERVICE;
use crate::logins::desktop::tests::{DESKTOP, DESKTOP_CLI, PASSWORD, cache, install};
use crate::logins::held::Source;

/// Long enough for one that somebody types in.
const ADDED: &str = "sk-ant-oat01-MARKER-added-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SETUP: &str = "sk-ant-oat01-MARKER-setup-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// A daemon on a Mac on which Claude Desktop is signed in, and may be read.
fn with_desktop(until: i64) -> World {
    let mut world = World::with_vault();
    install(&world.home, "Claude", &cache(until), PASSWORD);
    let keychain = MemoryKeychain::new(world.home.file("desktop-keychain-db", ""));
    keychain.has(Some((SERVICE, PASSWORD, UtcMs(NOW))));
    world.desktop = Some(keychain);
    world.server.is_of(DESKTOP, "acme");
    world.server.is_of(DESKTOP_CLI, "acme");
    world
}

fn desktop_asked(world: &World) -> Vec<&'static str> {
    world.desktop.as_ref().unwrap().asked()
}

fn vault(world: &World) -> String {
    world.vault.as_ref().unwrap().text().unwrap_or_default()
}

/// Nothing but the vault has a token in it.
fn is_clean(world: &World) {
    let kept = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap_or_default();
    let all = [
        kept,
        format!("{:?}", world.facts),
        format!("{:?}", world.says),
    ];
    let rows = format!("{:?}", world.asking.tokens(world.now()));
    for text in all.iter().chain([&rows]) {
        assert!(!text.contains("MARKER"), "{text}");
    }
}

#[test]
fn desktop_is_read_once_and_what_it_has_is_kept_so_that_a_restart_asks_nobody() {
    let mut world = with_desktop(NOW + 300 * 24 * HOUR);
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    assert!(vault(&world).contains(DESKTOP) && vault(&world).contains(DESKTOP_CLI));
    // Never what renews a login: Pacer renews none.
    assert!(!vault(&world).contains("sk-ant-ort01"), "{}", vault(&world));
    // Both of the account's, in turns.
    let asked = world.run(20 * MINUTE);
    let desktop = asked.iter().filter(|(_, token)| token == DESKTOP).count();
    assert!(desktop >= 4, "{asked:?}");
    // From the first: the second waits its turn, before it answered for anybody too.
    assert!(
        asked.windows(2).all(|two| two[1].0 - two[0].0 == 150),
        "{asked:?}"
    );
    let read = accounts_read(&world.facts);
    assert_eq!(
        read,
        [("usage-endpoint".to_owned(), "anthropic/acme".to_owned())]
    );
    assert!(desktop_asked(&world).is_empty());

    world.restart();
    world.run(10 * MINUTE);
    assert!(desktop_asked(&world).is_empty());
    // Desktop writes its logins again, and what Pacer has of them still works.
    install(
        &world.home,
        "Claude",
        &cache(NOW + 301 * 24 * HOUR),
        PASSWORD,
    );
    world.run(MINUTE);
    assert!(desktop_asked(&world).is_empty());
    let rows = world.asking.tokens(world.now());
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.source == Source::Desktop && row.is_kept)
    );
    assert!(rows.iter().all(|row| {
        row.account
            .as_ref()
            .is_some_and(|it| it.as_str() == "anthropic/acme")
    }));
    assert!(rows.iter().all(|row| row.next.is_some()));
    is_clean(&world);
}

#[test]
fn what_was_kept_of_desktop_is_asked_with_only_while_somebody_allows_it() {
    let mut world = with_desktop(NOW + 300 * 24 * HOUR);
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    world.server.asked();
    let is_desktops = |token: &str| token == DESKTOP || token == DESKTOP_CLI;
    // Turned off: kept, and not asked with.
    let keychain = world.desktop.take();
    let asked = world.run(20 * MINUTE);
    assert!(
        !asked.iter().any(|(_, token)| is_desktops(token)),
        "{asked:?}"
    );
    let rows = world.asking.tokens(world.now());
    assert!(!rows.iter().any(|row| row.source == Source::Desktop));
    assert!(vault(&world).contains(DESKTOP));
    // On again: they still work, so nobody is asked for Desktop's key.
    world.desktop = keychain;
    let asked = world.run(10 * MINUTE);
    assert!(
        asked.iter().any(|(_, token)| is_desktops(token)),
        "{asked:?}"
    );
    assert!(desktop_asked(&world).is_empty());
}

#[test]
fn a_copy_of_the_keychains_login_is_not_asked_with_while_the_keychain_is_off() {
    use crate::logins::file::tests::TOKEN;
    let mut world = World::with_keychain();
    world.vault = Some(MemoryVault::default());
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, "");
    world.round();
    assert!(vault(&world).contains(TOKEN));
    world.server.asked();
    world.may_look = false;
    let asked = world.run(30 * MINUTE);
    assert!(asked.is_empty(), "{asked:?}");
    assert!(vault(&world).contains(TOKEN), "kept meanwhile");
    world.may_look = true;
    assert!(!world.run(10 * MINUTE).is_empty());
}

#[test]
fn tokens_of_one_place_that_answered_for_nobody_yet_take_turns_as_one_accounts() {
    let pool: Vec<String> = (1..=3)
        .map(|nth| format!("sk-ant-oat01-MARKER-pool-{nth}-{}", "c".repeat(40)))
        .collect();
    let list: Vec<String> = pool
        .iter()
        .map(|token| format!(r#"{{"credential":{{"accessToken":"{token}"}},"source":"parked"}}"#))
        .collect();
    let mut world = World::with_vault();
    world
        .vault
        .as_ref()
        .unwrap()
        .left(&[&format!("[{}]", list.join(","))]);
    for token in &pool {
        world.server.is_of(token, "acme");
    }
    let asked = world.run(10 * MINUTE);
    let times: Vec<i64> = asked.iter().map(|(at, _)| *at).collect();
    assert_eq!(times[..3], [0, 100, 200], "{asked:?}");
    for token in &pool {
        assert!(asked.iter().any(|(_, it)| it == token), "{asked:?}");
    }
    is_clean(&world);
}

fn vault_asked(world: &World) -> Vec<&'static str> {
    world.vault.as_ref().unwrap().asked()
}

/// Desktop's key, as the Mac app kept a copy of it until 0.10.
fn left_by_the_app(world: &World, key: &str) {
    world.vault.as_ref().unwrap().left_desktop_key(Some(key));
}

#[test]
fn the_mac_apps_copy_of_desktops_key_opens_its_logins_and_nobody_is_asked() {
    let mut world = with_desktop(NOW + 300 * 24 * HOUR);
    left_by_the_app(&world, PASSWORD);
    world.round();
    assert!(desktop_asked(&world).is_empty());
    assert!(vault_asked(&world).contains(&"earlier key"));
    assert!(vault(&world).contains(DESKTOP) && vault(&world).contains(DESKTOP_CLI));
    // Used, and kept nowhere.
    assert!(!vault(&world).contains(PASSWORD));
    let kept = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap();
    let said = format!("{kept}{:?}{:?}", world.says, world.facts);
    assert!(!said.contains(PASSWORD), "{said}");
    let asked = world.run(10 * MINUTE);
    assert!(asked.iter().any(|(_, token)| token == DESKTOP), "{asked:?}");
    assert!(desktop_asked(&world).is_empty());
    // Looked for once while the daemon runs.
    assert!(!vault_asked(&world).contains(&"earlier key"));
    is_clean(&world);
}

#[test]
fn a_copy_of_desktops_key_that_opens_nothing_any_more_leaves_it_to_the_keychain() {
    let mut world = with_desktop(NOW + HOUR);
    left_by_the_app(&world, "a key that Desktop had once");
    world.round();
    assert!(vault_asked(&world).contains(&"earlier key"));
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    assert!(vault(&world).contains(DESKTOP));
    // Later the keychain alone: the copy was looked for once.
    world.clock.set(UtcMs(NOW + 2 * HOUR));
    install(&world.home, "Claude", &cache(NOW + 9 * HOUR), PASSWORD);
    world.run(MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    assert!(!vault_asked(&world).contains(&"earlier key"));
    is_clean(&world);
}

#[test]
fn the_copy_of_desktops_key_is_not_looked_for_while_desktop_is_off() {
    let mut world = with_desktop(NOW + 300 * 24 * HOUR);
    left_by_the_app(&world, PASSWORD);
    let keychain = world.desktop.take();
    world.run(10 * MINUTE);
    assert!(!vault_asked(&world).contains(&"earlier key"));
    assert!(!vault(&world).contains(DESKTOP));
    world.desktop = keychain;
    world.run(MINUTE);
    assert!(vault_asked(&world).contains(&"earlier key"));
    assert!(desktop_asked(&world).is_empty());
    assert!(vault(&world).contains(DESKTOP));
}

#[test]
fn desktop_is_read_again_only_when_what_was_kept_of_it_works_no_more() {
    let mut world = with_desktop(NOW + HOUR);
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    world.clock.set(UtcMs(NOW + 2 * HOUR));
    // They ended, and nothing else changed: nothing to read.
    world.run(MINUTE);
    assert!(desktop_asked(&world).is_empty());
    assert!(!vault(&world).contains("MARKER"));
    install(&world.home, "Claude", &cache(NOW + 9 * HOUR), PASSWORD);
    world.run(MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    assert!(vault(&world).contains(DESKTOP));
}

#[test]
fn a_no_from_the_keychain_stands_until_somebody_turns_desktop_on_again() {
    let mut world = with_desktop(NOW + HOUR);
    let keychain = world.desktop.as_ref().unwrap();
    keychain.refuses(Some(PlatformError::Denied));
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    // And that nobody is asked, as nothing else is here.
    let said: Vec<_> = world
        .says
        .iter()
        .filter(|it| it.contains("Desktop"))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", world.says);
    assert!(said[0].contains("pacer online desktop on"));
    world.restart();
    world.run(10 * MINUTE);
    assert!(desktop_asked(&world).is_empty());
    assert!(world.server.asked().is_empty());
    // Desktop's logins as they were: the one who turns it on again is asked all the same.
    world.desktop_since = Some(world.now());
    world.desktop.as_ref().unwrap().refuses(None);
    world.clock.set(UtcMs(world.now().0 + SECOND_MS));
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    assert_eq!(world.server.asked().len(), 1);
}

#[test]
fn a_dialog_that_nobody_answers_is_not_brought_up_again_until_desktop_changes() {
    let mut world = with_desktop(NOW + HOUR);
    world
        .desktop
        .as_ref()
        .unwrap()
        .refuses(Some(PlatformError::TooSlow));
    world.round();
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    let mut said = world.says.iter().filter(|it| it.contains("too long"));
    assert!(
        said.next_back()
            .unwrap()
            .contains("pacer online desktop on")
    );
    world.restart();
    world.run(HOUR);
    assert!(desktop_asked(&world).is_empty());
    // Turned on again, with nothing changed in Desktop: once, as the sentence said.
    world.desktop_since = Some(world.now());
    world.run(10 * MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    world.run(10 * MINUTE);
    assert!(desktop_asked(&world).is_empty());
    install(&world.home, "Claude", &cache(NOW + 3 * HOUR), PASSWORD);
    world.run(MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    // A locked keychain asks nobody, and is tried again after a while.
    world
        .desktop
        .as_ref()
        .unwrap()
        .refuses(Some(PlatformError::Unavailable("locked")));
    install(&world.home, "Claude", &cache(NOW + 4 * HOUR), PASSWORD);
    world.clock.set(UtcMs(NOW + 5 * HOUR));
    world.run(MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
    world.run(9 * MINUTE);
    assert!(desktop_asked(&world).is_empty());
    world.run(MINUTE);
    assert_eq!(desktop_asked(&world), ["find", "read"]);
}

#[test]
fn an_earlier_login_of_claude_code_stays_a_turn_until_it_ends() {
    let mut world = World::with_vault();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "acme");
    world.sign_in(TOKEN, "");
    world.run(MINUTE);
    // Claude Code has another one now. The first is good for eight hours.
    world.sign_in(SECOND, "");
    let asked = world.run(HOUR);
    let first = asked.iter().filter(|(_, token)| token == TOKEN).count();
    let second = asked.iter().filter(|(_, token)| token == SECOND).count();
    assert!(first >= 11 && second >= 11, "{asked:?}");
    let rows = world.asking.tokens(world.now());
    let removable: Vec<_> = rows
        .iter()
        .map(|row| (row.source, row.is_removable))
        .collect();
    assert_eq!(
        removable,
        [(Source::ClaudeCode, false), (Source::ClaudeCode, true)]
    );
    // It is not accepted any more: let go, without a word.
    world.server.refuses(TOKEN, 401);
    world.run(10 * MINUTE);
    assert!(world.says.is_empty(), "{:?}", world.says);
    assert!(!vault(&world).contains(TOKEN));
    world.run(20 * MINUTE);
    assert!(world.server.asked().iter().all(|token| token == SECOND));
    world.clock.set(UtcMs(NOW + 9 * HOUR));
    world.round();
    assert!(!vault(&world).contains("MARKER"));
    is_clean(&world);
}

fn answers(world: &World, status: u16, body: &str) {
    let reply = Reply {
        status,
        headers: vec![("anthropic-organization-id".into(), "globex".into())],
        body: body.as_bytes().to_vec(),
    };
    world.server.says(ADDED, Ok(reply.clone()));
    world.server.says(SETUP, Ok(reply));
}

fn checked(world: &World, token: &str) -> Checked {
    let token = Secret::new(format!("  {token}\n"));
    check(&world.server, &token, &WriterId::new("w1"), world.now())
}

#[test]
fn a_token_that_somebody_adds_is_asked_with_once_and_kept_only_if_it_can_tell() {
    let mut world = World::with_vault();
    for (text, why) in [
        ("sk-ant-api03-xyz", "API key"),
        ("sk-ant-sid01-xyz", "session cookie"),
        ("sk-ant-oat01-short", "begins with"),
        ("hello", "begins with"),
    ] {
        let Checked::NoToken(said) = checked(&world, text) else {
            panic!("{text}");
        };
        assert!(said.contains(why), "{said}");
    }
    assert!(world.server.asked().is_empty());
    let scope = r#"{"type":"error","error":{"type":"permission_error","message":"OAuth token does not meet scope requirement user:profile"}}"#;
    answers(&world, 403, scope);
    assert!(matches!(checked(&world, SETUP), Checked::RequestsOnly));
    answers(&world, 401, "{}");
    assert!(matches!(checked(&world, SETUP), Checked::NotAccepted));
    answers(&world, 429, "{}");
    assert!(matches!(checked(&world, SETUP), Checked::TooOften));
    // Trimmed, as it went to the server.
    assert_eq!(world.server.asked(), [SETUP, SETUP, SETUP]);

    answers(&world, 200, crate::logins::answer::tests::ANSWER);
    let Checked::Answered(added) = checked(&world, ADDED) else {
        panic!("not answered");
    };
    let mut round = Round::default();
    world.asking.add(added, &mut round);
    assert!(!round.facts.is_empty());
    world.round();
    assert!(vault(&world).contains(ADDED));
    let rows = world.asking.tokens(world.now());
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!((row.source, row.is_removable), (Source::Added, true));
    assert_eq!(
        row.account.as_ref().map(AccountId::as_str),
        Some("anthropic/globex")
    );
    assert_eq!(row.last.map(|last| last.outcome), Some(Outcome::Answered));
    // Asked with once more five minutes after the check, and not sooner.
    world.server.asked();
    assert_eq!(world.times(6 * MINUTE), [300]);
    is_clean(&world);

    // Taken away by the start of its id, and not asked with again.
    let mut round = Round::default();
    assert_eq!(
        world.asking.remove("", None, world.now(), &mut round),
        Removed::Unknown
    );
    let id = row.id.clone();
    let removed = world.asking.remove(&id[..6], None, world.now(), &mut round);
    assert_eq!(removed, Removed::Removed(id));
    world.round();
    assert!(!vault(&world).contains(ADDED));
    assert!(world.times(HOUR).is_empty());
    assert!(world.asking.tokens(world.now()).is_empty());
}

#[test]
fn a_token_that_somebody_added_and_the_server_signs_out_is_let_go_with_a_word() {
    let mut world = World::with_vault();
    answers(&world, 200, crate::logins::answer::tests::ANSWER);
    let Checked::Answered(added) = checked(&world, ADDED) else {
        panic!("not answered");
    };
    world.asking.add(added, &mut Round::default());
    world.round();
    let id = world.asking.tokens(world.now())[0].id.clone();
    world.server.refuses(ADDED, 401);
    world.run(HOUR);
    assert!(!vault(&world).contains(ADDED));
    let said: Vec<_> = world
        .says
        .iter()
        .filter(|it| it.contains("added"))
        .collect();
    assert_eq!(said.len(), 1, "{:?}", world.says);
    assert!(said[0].contains(&id[..12]) && said[0].contains("pacer tokens add"));
    assert!(world.says.iter().all(|it| !it.contains(ADDED)));
    world.run(HOUR);
    assert_eq!(
        world.says.iter().filter(|it| it.contains("added")).count(),
        1
    );
}

#[test]
fn a_token_taken_away_while_limits_are_off_is_gone_from_the_vault_at_once() {
    let mut world = World::with_vault();
    answers(&world, 200, crate::logins::answer::tests::ANSWER);
    let Checked::Answered(added) = checked(&world, ADDED) else {
        panic!("not answered");
    };
    world.asking.add(added, &mut Round::default());
    world.round();
    assert!(vault(&world).contains(ADDED));
    world.is_online = false;
    world.run(10 * MINUTE);
    let id = world.asking.tokens(world.now())[0].id.clone();
    let mut round = Round::default();
    let held = world.vault.as_ref().map(|vault| vault as &dyn Vault);
    let removed = world.asking.remove(&id, held, world.now(), &mut round);
    assert_eq!(removed, Removed::Removed(id));
    assert!(!vault(&world).contains(ADDED), "{}", vault(&world));
}

#[test]
fn claude_codes_own_login_is_not_taken_away_by_pacer() {
    let mut world = World::with_vault();
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, "");
    world.round();
    let id = world.asking.tokens(world.now())[0].id.clone();
    let mut round = Round::default();
    let removed = world.asking.remove(&id, None, world.now(), &mut round);
    assert_eq!(removed, Removed::Elsewhere(Source::ClaudeCode));
}

#[test]
fn a_vault_that_cannot_be_opened_is_not_written_and_asks_nobody() {
    let mut world = World::with_vault();
    world.vault = Some(MemoryVault::default());
    let held = world.vault.as_ref().unwrap();
    let before = format!(r#"{{"tokens":[{{"token":"{ADDED}","source":"added","added":{NOW}}}]}}"#);
    held.put(Some(&before));
    held.refuses(Some(PlatformError::Unavailable("it would ask")));
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, "");
    world.run(5 * MINUTE);
    assert_eq!(world.vault.as_ref().unwrap().asked(), ["open"]);
    assert_eq!(world.says.len(), 1, "{:?}", world.says);
    assert!(world.says[0].contains("signed otherwise"));
    assert!(world.says[0].contains("Keychain Access"));
    assert_eq!(vault(&world), before, "not written over");
    world.vault.as_ref().unwrap().refuses(None);
    world.run(6 * MINUTE);
    assert_eq!(world.vault.as_ref().unwrap().asked(), ["open", "keep"]);
    // Nothing lost: what was there, and what came meanwhile.
    assert!(vault(&world).contains(ADDED) && vault(&world).contains(TOKEN));
}
