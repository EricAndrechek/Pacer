//! When each account's login ends, how it is renewed, and when an account is signed out.

use pacer_domain::{AccountId, LoginEnd, Renew};
use pacer_ports::testing::MemoryKeychain;

use super::*;
use crate::logins::desktop::SERVICE as DESKTOP_KEY;
use crate::logins::desktop::tests::{DESKTOP, DESKTOP_CLI, PASSWORD, cache, install};

const DAY: i64 = 24 * HOUR;
const THIRD: &str = "sk-ant-oat01-MARKER-initech";

/// What a login says of the end of its sign-in, which no renewal changes.
fn ending(at: i64) -> String {
    format!(r#","refreshTokenExpiresAt":{at}"#)
}

fn account(name: &str) -> AccountId {
    AccountId::in_realm("anthropic", name)
}

fn of(name: &str, ends: i64, renew: Renew, signed_out: bool) -> LoginEnd {
    LoginEnd {
        account: account(name),
        ends: UtcMs(ends),
        renew,
        signed_out,
    }
}

fn ends(world: &World) -> Vec<LoginEnd> {
    world.asking.login_ends(world.now())
}

#[test]
fn the_freshest_login_of_an_account_says_when_it_ends() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "acme");
    // Nothing before the server said whose it is.
    world.sign_in(TOKEN, &ending(NOW + 10 * DAY));
    assert!(ends(&world).is_empty());
    let other = login(SECOND, &ending(NOW + 20 * DAY)).replace("1797600000000", "1897600000000");
    world.put(".config/claude/.credentials.json", &other);
    world.run(10 * MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 20 * DAY, Renew::Agent, false)]
    );
    // Also once that one is gone, and after a restart: it is kept.
    fs::remove_file(world.home.path().join(".config/claude/.credentials.json")).unwrap();
    world.restart();
    world.run(MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 20 * DAY, Renew::Agent, false)]
    );
    // Signed in again: the new end.
    world.sign_in(THIRD, &ending(NOW + 40 * DAY));
    world.server.is_of(THIRD, "acme");
    world.run(MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 40 * DAY, Renew::Agent, false)]
    );
    let kept = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap();
    assert!(!kept.contains("MARKER"), "{kept}");
    // Not while limits are off: then nothing is read, and nothing is written down.
    world.is_online = false;
    world.sign_in(TOKEN, &ending(NOW + 50 * DAY));
    world.run(MINUTE);
    let still = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap();
    assert!(still.contains(&(NOW + 40 * DAY).to_string()), "{still}");
}

#[test]
fn a_login_of_claude_swap_is_renewed_with_its_number() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    let swap = |file: &str| format!(".local/share/claude-swap/{file}");
    world.put(&swap("sequence.json"), ROSTER_TEXT);
    world.park(2, "two@globex.example", SECOND, &ending(NOW + 3 * DAY));
    // The one in use is its first.
    world.sign_in(TOKEN, &ending(NOW + 9 * DAY));
    world.run(MINUTE);
    let expected = [
        of("acme", NOW + 9 * DAY, Renew::Switcher(1), false),
        of("globex", NOW + 3 * DAY, Renew::Switcher(2), false),
    ];
    assert_eq!(ends(&world), expected);
    // On a Mac it keeps those not in use in the keychain, which is not read: what was seen of
    // them stays, also when it was not seen by this daemon.
    fs::remove_dir_all(world.home.path().join(swap("credentials"))).unwrap();
    world.restart();
    world.run(MINUTE);
    assert_eq!(ends(&world), expected);
    // Its end passed, and no token of it answers: signed out, and still renewed with it.
    world.clock.set(UtcMs(NOW + 4 * DAY));
    world.sign_in(TOKEN, &ending(NOW + 9 * DAY));
    world.run(MINUTE);
    let globex = &ends(&world)[1];
    assert_eq!(globex.renew, Renew::Switcher(2));
    assert!(globex.signed_out);
}

#[test]
fn claude_desktop_renews_its_own_and_ends_nothing() {
    let mut world = World::with_vault();
    install(&world.home, "Claude", &cache(NOW + 300 * DAY), PASSWORD);
    let keychain = MemoryKeychain::new(world.home.file("desktop-keychain-db", ""));
    keychain.has(Some((DESKTOP_KEY, PASSWORD, UtcMs(NOW))));
    world.desktop = Some(keychain);
    world.server.is_of(DESKTOP, "acme");
    world.server.is_of(DESKTOP_CLI, "acme");
    world.run(20 * MINUTE);
    assert!(!accounts_read(&world.facts).is_empty());
    assert!(ends(&world).is_empty());
    // Claude Code's login of the same account ends, whatever Desktop's does.
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, &ending(NOW + DAY));
    world.run(10 * MINUTE);
    assert_eq!(ends(&world), [of("acme", NOW + DAY, Renew::Agent, false)]);
    // And Claude Code is signed out once its last token ended: Desktop's answering does not
    // sign it in.
    world.clock.set(UtcMs(NOW + 2 * DAY));
    let asked = world.run(10 * MINUTE);
    let is_desktops = |token: &str| token == DESKTOP || token == DESKTOP_CLI;
    assert!(
        asked.iter().any(|(_, token)| is_desktops(token)),
        "{asked:?}"
    );
    assert_eq!(ends(&world), [of("acme", NOW + DAY, Renew::Agent, true)]);
}

#[test]
fn an_account_is_signed_out_once_its_end_passed_and_no_token_of_it_answers() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    // Its sessions go on for as long as the token that the login gave lasts: eight hours here.
    world.sign_in(TOKEN, &ending(NOW + 2 * HOUR));
    world.run(10 * MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 2 * HOUR, Renew::Agent, false)]
    );
    world.clock.set(UtcMs(NOW + 3 * HOUR));
    world.run(MINUTE);
    assert!(!ends(&world)[0].signed_out);
    world.clock.set(UtcMs(NOW + 9 * HOUR));
    world.run(MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 2 * HOUR, Renew::Agent, true)]
    );
    // Somebody signed in again.
    world.sign_in(SECOND, &ending(NOW + 30 * DAY));
    world.server.is_of(SECOND, "acme");
    world.run(MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 30 * DAY, Renew::Agent, false)]
    );
}

#[test]
fn an_account_whose_every_login_is_refused_is_signed_out_before_its_end() {
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, &ending(NOW + 20 * DAY));
    world.run(10 * MINUTE);
    assert!(!ends(&world)[0].signed_out);
    world.server.refuses(TOKEN, 401);
    world.run(10 * MINUTE);
    assert_eq!(
        ends(&world),
        [of("acme", NOW + 20 * DAY, Renew::Agent, true)]
    );
    // One that somebody switched away from is not signed out: it can come back.
    let mut world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.sign_in(TOKEN, &ending(NOW + 20 * DAY));
    world.run(10 * MINUTE);
    world.clock.set(UtcMs(NOW + DAY));
    world.sign_in(SECOND, &ending(NOW + 25 * DAY));
    world.run(10 * MINUTE);
    let expected = [
        of("acme", NOW + 20 * DAY, Renew::Agent, false),
        of("globex", NOW + 25 * DAY, Renew::Agent, false),
    ];
    assert_eq!(ends(&world), expected);
}
