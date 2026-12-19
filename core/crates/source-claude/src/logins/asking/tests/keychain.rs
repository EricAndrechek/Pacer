//! Claude Code's login in a keychain, as on a Mac. The keychain here is one in memory, and
//! counts how often it is asked.

use pacer_domain::AccountId;
use pacer_ports::PlatformError;

use super::super::super::keychain::{SERVICE, service};
use super::super::super::{LoginSeen, LoginState, NoLogin, Place, logins, signed_in_at};
use super::*;
use crate::Places;

impl World {
    /// What was asked of the keychain since the last time.
    fn keychain_asked(&self) -> Vec<&'static str> {
        self.keychain.as_ref().unwrap().asked()
    }

    fn refuses(&self, error: Option<PlatformError>) {
        self.keychain.as_ref().unwrap().refuses(error);
        self.touch_keychain();
    }

    fn hides(&self, error: Option<PlatformError>) {
        self.keychain.as_ref().unwrap().hides(error);
        self.touch_keychain();
    }

    fn state(&self) -> LoginState {
        self.seen(true)[0].state
    }

    fn kept(&self) -> std::path::PathBuf {
        self.home.path().join("data/asked.json")
    }

    fn seen(&self, may_look: bool) -> Vec<LoginSeen> {
        let places = &self.asking.files.places;
        let mut seen = logins(places, may_look, &self.kept(), self.now());
        seen.retain(|login| login.state != LoginState::Not(NoLogin::Missing));
        seen
    }

    /// Whose a session is that began then, for a command.
    fn began(&self, at: UtcMs) -> Option<String> {
        let keychain = self.keychain.as_ref();
        let keychain = keychain.map(|keychain| keychain as &dyn pacer_ports::Keychain);
        let account = signed_in_at(&self.asking.files.places, keychain, &self.kept(), at);
        account.as_ref().map(AccountId::as_str).map(str::to_owned)
    }
}

fn with(token: &str) -> World {
    let world = World::with_keychain();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.sign_in(token, ULTRA);
    world
}

#[test]
fn it_is_read_when_it_is_another_and_at_no_other_time() {
    let mut world = with(TOKEN);
    assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
    assert_eq!(world.keychain_asked(), ["find", "read"]);
    assert_eq!(links(&world.facts, world.now())[0].1, "anthropic/acme");
    // The server is asked again and again, and the keychain is not.
    assert!(world.run(3 * HOUR).len() > 10);
    assert!(world.keychain_asked().is_empty());

    // Some program puts something else into it. It was read in the very second in which it was
    // written, so the first time it could be that Claude Code wrote twice in that.
    for expected in [&["find", "read"][..], &["find"], &["find"]] {
        world.touch_keychain();
        world.run(MINUTE);
        assert_eq!(world.keychain_asked(), expected);
    }

    world.sign_in(SECOND, "");
    world.clock.set(UtcMs(world.now().0 + 3 * SECOND_MS));
    let asked = world.run(MINUTE);
    assert_eq!(asked[0], (0, SECOND.to_owned()));
    assert_eq!(world.keychain_asked(), ["find", "read"]);
    world.touch_keychain();
    world.run(MINUTE);
    assert_eq!(world.keychain_asked(), ["find"]);
    assert!(world.says.is_empty(), "{:?}", world.says);
    // A daemon that starts anew has nothing of it.
    world.restart();
    world.run(MINUTE);
    assert_eq!(world.keychain_asked(), ["find", "read"]);

    world.sign_out();
    assert!(world.run(HOUR).is_empty());
    assert_eq!(world.keychain_asked(), ["find"]);
    assert_eq!(world.says.len(), 1);
    assert!(world.says[0].contains("in the keychain or in a file"));
}

#[test]
fn one_that_is_written_twice_in_a_second_is_read_twice() {
    let mut world = with(TOKEN);
    world.round();
    world.clock.set(UtcMs(NOW + 400));
    world.sign_in(SECOND, "");
    world.round();
    assert_eq!(world.keychain_asked(), ["find", "read", "find", "read"]);
    let login = world.asking.files.own[0].login.as_ref().ok().unwrap();
    assert_eq!(login.token.expose(), SECOND);
}

#[test]
fn a_file_counts_where_the_keychain_has_no_item() {
    let file = ".claude/.credentials.json";
    let mut world = with(TOKEN);
    world.put(file, &login(SECOND, ""));
    assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
    world.sign_out();
    assert_eq!(world.run(MINUTE), [(0, SECOND.to_owned())]);
    assert_eq!(world.seen(true)[0].place, {
        Place::File(world.home.path().join(file))
    });
    // On a Mac there are often only those of MCP servers in it.
    let mut world = with(TOKEN);
    world.put(file, r#"{"mcpOAuth":{}}"#);
    assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
    assert!(world.says.is_empty());
}

#[test]
fn after_a_no_it_is_left_alone() {
    for is_found in [true, false] {
        let mut world = with(TOKEN);
        world.put(".claude/.credentials.json", &login(SECOND, ""));
        match is_found {
            true => world.refuses(Some(PlatformError::Denied)),
            false => world.hides(Some(PlatformError::Denied)),
        }
        assert!(world.run(HOUR).is_empty());
        // Whatever happens, until the daemon starts again.
        world.refuses(None);
        world.hides(None);
        world.sign_in(SECOND, "");
        assert!(world.run(HOUR).is_empty());
        world.may_look = false;
        world.run(MINUTE);
        world.sign_out();
        world.sign_in(TOKEN, "");
        world.may_look = true;
        world.run(HOUR);
        assert_eq!(world.state(), LoginState::Not(NoLogin::Refused));
        world.says.retain(|said| said.contains("keychain"));
        assert_eq!(world.says.len(), 1, "{:?}", world.says);
        assert!(world.says[0].contains("(not permitted)"));
        let asked = world.keychain_asked();
        assert_eq!(asked, ["find", "read"][..1 + usize::from(is_found)]);
        // Nor by a command.
        assert_eq!(world.began(world.now()), None);
        assert!(world.keychain_asked().is_empty());
        world.restart();
        assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
    }
}

/// A computer with no time for it, or a dialog that nobody answers.
#[test]
fn one_that_is_slow_is_read_once_more_after_a_while() {
    let failed = PlatformError::Failed {
        what: "asking the keychain",
        code: Some(5),
    };
    let slow = [NoLogin::Slow, NoLogin::StillSlow];
    for (error, why) in [
        (PlatformError::TooSlow, slow),
        (failed, [NoLogin::Failed; 2]),
    ] {
        let mut world = with(TOKEN);
        world.put(".claude/.credentials.json", &login(SECOND, ""));
        world.refuses(Some(error.clone()));
        assert!(world.run(9 * MINUTE).is_empty());
        // Something else in it changed.
        world.touch_keychain();
        assert!(world.run(30 * SECOND_MS).is_empty());
        assert_eq!(world.keychain_asked(), ["find", "read", "find"]);
        assert_eq!(world.state(), LoginState::Not(why[0]));
        assert_eq!(world.began(world.now()), None);
        assert!(world.keychain_asked().is_empty());

        // Fine again, in time for the second time.
        world.refuses(None);
        assert_eq!(world.run(MINUTE), [(30, TOKEN.to_owned())]);
        assert_eq!(world.keychain_asked(), ["find", "find", "read"]);
        assert_eq!(world.state(), LoginState::Usable);
        assert_eq!(world.says.len(), 1, "{:?}", world.says);

        // Slow for ever, with the next one, whatever else happens.
        world.refuses(Some(error));
        world.sign_in(SECOND, "");
        for _ in 0..10 {
            assert!(world.run(HOUR).is_empty());
            world.touch_keychain();
        }
        world.may_look = false;
        world.run(MINUTE);
        world.may_look = true;
        world.run(HOUR);
        let mut asked = world.keychain_asked();
        asked.retain(|what| *what == "read");
        assert_eq!(asked.len(), 2);
        assert_eq!(world.state(), LoginState::Not(why[1]));
        world
            .says
            .retain(|said| said.contains("item in the keychain"));
        let expected = if why[0] == why[1] { 1 } else { 2 };
        assert_eq!(world.says.len(), expected, "{:?}", world.says);

        // Claude Code renews it, and that is another one.
        world.refuses(None);
        world.sign_in(TOKEN, "");
        assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
        assert_eq!(world.state(), LoginState::Usable);
    }
}

/// That brings up nothing, so it is asked until there is an answer.
#[test]
fn its_date_is_asked_for_until_it_comes() {
    let failed = PlatformError::Failed {
        what: "asking the keychain",
        code: None,
    };
    let locked = PlatformError::Unavailable("it is locked");
    for (error, why) in [
        (PlatformError::TooSlow, NoLogin::Slow),
        (failed, NoLogin::Failed),
        (locked, NoLogin::Locked),
    ] {
        let mut world = with(TOKEN);
        world.clock.set(UtcMs(NOW + 3 * SECOND_MS));
        world.run(HOUR);
        world.keychain_asked();
        // Once, and then nothing in it changes any more.
        world.hides(Some(error.clone()));
        world.round();
        world.keychain.as_ref().unwrap().hides(None);
        assert_eq!(world.state(), LoginState::Not(why));
        assert!(world.run(MINUTE).is_empty());
        assert_eq!(world.keychain_asked(), ["find"]);
        assert_eq!(world.state(), LoginState::Not(why));
        // It is the one that is known, and is not read for that.
        world.run(HOUR);
        assert_eq!(world.keychain_asked(), ["find"]);
        assert_eq!(world.state(), LoginState::Usable);
        assert_eq!(world.says.len(), 1, "{:?}", world.says);

        // For ever: once a minute, also if the file changes all the time.
        world.hides(Some(error));
        for _ in 0..60 {
            world.touch_keychain();
            assert!(world.run(MINUTE).is_empty());
        }
        assert_eq!(world.keychain_asked(), ["find"; 60]);
        assert_eq!(world.says.len(), 1, "{:?}", world.says);
        world.hides(None);
        assert!(!world.run(10 * MINUTE).is_empty());
        // Whoever worked all the time is known for all of it.
        let told = links(&world.facts, world.now());
        assert_eq!(told.last().unwrap().1, "anthropic/acme", "{told:?}");
    }
}

#[test]
fn a_locked_one_is_tried_again_when_something_in_it_changes() {
    let mut world = with(TOKEN);
    world.clock.set(UtcMs(NOW + 3 * SECOND_MS));
    world.run(HOUR);
    world.keychain_asked();
    world.refuses(Some(PlatformError::Unavailable("it is locked")));
    // The one that is known is still known. Then Claude Code renews it.
    assert!(!world.run(HOUR).is_empty());
    world.keychain_asked();
    world.server.is_of("renewed", "acme");
    world.sign_in("renewed", &whose::sign_in_number(0));
    assert!(world.run(HOUR).is_empty());
    assert_eq!(world.keychain_asked(), ["find", "read"]);
    assert_eq!(world.says.len(), 1, "{:?}", world.says);
    assert!(world.says[0].contains("is locked"), "{:?}", world.says);
    world.refuses(None);
    assert_eq!(world.run(MINUTE), [(0, "renewed".to_owned())]);
    assert_eq!(world.keychain_asked(), ["find", "read"]);
}

#[test]
fn it_is_not_asked_where_nobody_wants_that() {
    let mut world = with(TOKEN);
    world.may_look = false;
    assert!(world.run(HOUR).is_empty());
    assert!(world.says[0].contains("in a file here"), "{:?}", world.says);
    (world.may_look, world.is_online) = (true, false);
    world.run(HOUR);
    assert!(world.keychain_asked().is_empty());
    assert!(world.seen(false).is_empty());
    // Turned on while the daemon runs, and off again.
    world.is_online = true;
    assert_eq!(world.run(MINUTE), [(0, TOKEN.to_owned())]);
    world.may_look = false;
    assert!(world.run(HOUR).is_empty());
    assert_eq!(world.keychain_asked(), ["find", "read"]);
    // Back, and the same: it was there all the time.
    world.may_look = true;
    world.run(MINUTE);
    let told = links(&world.facts, world.now());
    let last: Vec<_> = told.iter().map(|link| link.1.as_str()).collect();
    assert_eq!(last.last(), Some(&"anthropic/acme"), "{told:?}");
}

/// They go by what the daemon wrote down, as each could bring up a dialog.
#[test]
fn commands_see_the_login_without_reading_it() {
    let mut world = with(TOKEN);
    let only = |world: &World| {
        let mut seen = world.seen(true);
        assert_eq!(seen.len(), 1, "{seen:?}");
        let seen = seen.remove(0);
        assert_eq!(seen.place, Place::Keychain);
        seen
    };
    assert_eq!(only(&world).state, LoginState::NotLooked);
    let began = world.now();
    world.clock.set(UtcMs(NOW + MINUTE));
    assert_eq!(world.began(world.now()), None);
    assert!(world.keychain_asked().is_empty());
    world.run(MINUTE);
    let seen = only(&world);
    assert_eq!(seen.state, LoginState::Usable);
    assert_eq!(seen.plan.as_deref(), Some("Ultra"));
    assert_eq!(seen.last.unwrap().outcome, Outcome::Answered);
    world.keychain_asked();

    // Whoever began after it was there has it, and who began in that second may not.
    let acme = Some("anthropic/acme".to_owned());
    assert_eq!(world.began(world.now()), acme);
    assert_eq!(world.began(UtcMs(began.0 + 999)), acme);
    assert_eq!(world.began(UtcMs(began.0 + 998)), None);
    assert_eq!(world.keychain_asked(), ["find"; 3]);
    // Nobody knows whose the new one is until the daemon has looked.
    world.sign_in(SECOND, "");
    world.clock.set(UtcMs(world.now().0 + 2 * SECOND_MS));
    assert_eq!(world.began(world.now()), None);
    world.run(MINUTE);
    assert_eq!(world.began(world.now()), Some("anthropic/globex".into()));
    world.sign_out();
    assert_eq!(world.began(world.now()), None);
    world.keychain_asked();

    let ended = UtcMs(world.now().0 + 9 * HOUR);
    let later = logins(&world.asking.files.places, true, &world.kept(), ended);
    assert!(later.iter().any(|it| it.state == LoginState::Ended));
    // Claude Code started with another folder has another item.
    let elsewhere = Places {
        config_dir: Some("/nonexistent/acme".into()),
        ..world.asking.files.places.clone()
    };
    let there = logins(&elsewhere, true, &world.kept(), world.now());
    assert_eq!(there[0].state, LoginState::NotLooked);

    let kept = fs::read_to_string(world.kept()).unwrap();
    let says = format!("{kept}{:?}{}", world.seen(true), world.says.join(""));
    assert!(kept.contains("\"keychain\":"), "{kept}");
    assert!(
        !says.contains("MARKER") && !says.contains("sk-ant"),
        "{says}"
    );
}

#[test]
fn each_folder_that_claude_code_is_told_of_has_its_own_item() {
    let named = |folder: Option<&str>| {
        service(&Places {
            home: "/Users/sam".into(),
            config_dir: folder.map(Into::into),
            ..Places::default()
        })
    };
    for folder in [None, Some("")] {
        assert_eq!(named(folder).as_deref(), Some(SERVICE));
    }
    // `printf %s "$CLAUDE_CONFIG_DIR" | shasum -a 256 | cut -c1-8`
    for (folder, piece) in [
        ("/Users/sam/.claude-work", "6b58ea1b"),
        ("~/acme", "9dfc4a15"),
    ] {
        assert_eq!(named(Some(folder)), Some(format!("{SERVICE}-{piece}")));
    }
    // Claude Code takes this as one folder, and Pacer as two. And a letter that can be
    // written in two ways would first have to be brought into one.
    assert_eq!(named(Some("/one,/two")), None);
    assert_eq!(named(Some("/Users/zoë/claude")), None);
}
