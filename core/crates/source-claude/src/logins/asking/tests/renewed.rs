//! What claude-swap says of the logins that it parked, which on a Mac only it can read: asked
//! only when that can change an answer.

use pacer_domain::{AccountId, LoginEnd, Renew, Zone};
use pacer_ports::PlatformError;

use super::*;

const DAY: i64 = 24 * HOUR;

fn ending(at: i64) -> String {
    format!(r#","refreshTokenExpiresAt":{at}"#)
}

fn swap(file: &str) -> String {
    format!(".local/share/claude-swap/{file}")
}

fn account(name: &str) -> AccountId {
    AccountId::in_realm("anthropic", name)
}

fn globex(world: &World) -> LoginEnd {
    let ends = world.asking.login_ends(world.now()).into_iter();
    ends.into_iter()
        .find(|it| it.account == account("globex"))
        .unwrap()
}

fn iso(at: i64) -> String {
    let at = UtcMs(at);
    let minute = Zone::utc().minute_of_day(at);
    let day = Zone::utc().day_of(at);
    format!(
        "{day}T{:02}:{:02}:{:02}Z",
        minute / 60,
        minute % 60,
        at.0 / 1000 % 60
    )
}

/// As `cswap list --json` prints it, with what Pacer does not read beside it.
fn listed(rows: &[(u64, i64)]) -> String {
    let rows = rows.iter().map(|(number, at)| {
        format!(
            r#"{{"number":{number},"email":"slot{number}@umbrella.example","organizationName":"Umbrella",
            "active":false,"usageStatus":"ok","loginExpiresAt":"{}"}}"#,
            iso(*at)
        )
    });
    let rows: Vec<String> = rows.collect();
    format!(
        r#"{{"schemaVersion":1,"activeAccountNumber":1,"accounts":[{}]}}"#,
        rows.join(",")
    )
}

/// claude-swap with acme in use and globex parked, whose login ends in two days, as on a
/// Mac: from then on its parked login is not read here.
fn parked_on_a_mac(world: &mut World) {
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.put(&swap("sequence.json"), ROSTER_TEXT);
    world.park(2, "two@globex.example", SECOND, &ending(NOW + 2 * DAY));
    world.sign_in(TOKEN, &ending(NOW + 20 * DAY));
    world.run(MINUTE);
    fs::remove_dir_all(world.home.path().join(swap("credentials"))).unwrap();
}

#[test]
fn a_login_that_claude_swap_renewed_is_seen_before_it_is_switched_to() {
    let mut world = World::new();
    parked_on_a_mac(&mut world);
    world.run(2 * MINUTE);
    assert_eq!(globex(&world).ends, UtcMs(NOW + 2 * DAY));
    // Somebody ran `cswap login 2`: it wrote its list again, and says the new end.
    world.swap.says(Some(Ok(listed(&[
        (1, NOW + 20 * DAY),
        (2, NOW + 30 * DAY),
    ]))));
    world.put(&swap("sequence.json"), ROSTER_TEXT);
    world.run(MINUTE);
    assert_eq!(world.swap.started(), 1);
    let renewed = LoginEnd {
        account: account("globex"),
        ends: UtcMs(NOW + 30 * DAY),
        renew: Renew::Switcher(2),
        signed_out: false,
    };
    assert_eq!(globex(&world), renewed);
    // Of what it printed only the number and the end are kept.
    let kept = fs::read_to_string(world.home.path().join("data/asked.json")).unwrap();
    assert!(!kept.contains("umbrella"), "{kept}");
    assert!(!kept.contains("Umbrella"), "{kept}");
    // Also after a restart, and with nothing near its end it is not asked again.
    world.restart();
    world.run(3 * HOUR);
    assert_eq!(globex(&world), renewed);
    assert_eq!(world.swap.started(), 0);
}

#[test]
fn an_account_that_was_signed_out_is_not_once_claude_swap_says_it_was_renewed() {
    let mut world = World::new();
    parked_on_a_mac(&mut world);
    // Its end passed, and the last token that Pacer kept of it too.
    world.clock.set(UtcMs(NOW + 4 * DAY));
    world.sign_in(TOKEN, &ending(NOW + 20 * DAY));
    world.run(MINUTE);
    assert!(globex(&world).signed_out);
    // While it is shown, claude-swap is asked once an hour.
    world.swap.says(Some(Ok(listed(&[(2, NOW + 33 * DAY)]))));
    world.run(HOUR + MINUTE);
    assert_eq!(world.swap.started(), 1);
    let globex = globex(&world);
    assert_eq!(
        (globex.ends, globex.signed_out),
        (UtcMs(NOW + 33 * DAY), false)
    );
}

#[test]
fn nobody_with_nothing_near_its_end_starts_it() {
    let mut world = World::new();
    world.swap.says(Some(Ok(listed(&[(2, NOW + 40 * DAY)]))));
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.put(&swap("sequence.json"), ROSTER_TEXT);
    world.park(2, "two@globex.example", SECOND, &ending(NOW + 10 * DAY));
    world.sign_in(TOKEN, &ending(NOW + 20 * DAY));
    world.run(6 * HOUR);
    assert_eq!(world.swap.started(), 0);
    // Nor somebody whose login of Claude Code's ends tomorrow, which claude-swap knows nothing
    // more of.
    let mut world = World::new();
    world.swap.says(Some(Ok(listed(&[(1, NOW + 40 * DAY)]))));
    world.server.is_of(TOKEN, "acme");
    world.sign_in(TOKEN, &ending(NOW + DAY));
    world.run(2 * HOUR);
    assert_eq!(world.swap.started(), 0);
    // Nor anybody with limits off, or where nothing may be started.
    let mut world = World::new();
    world.may_start = false;
    parked_on_a_mac(&mut world);
    world.swap.says(Some(Ok(listed(&[(2, NOW + 40 * DAY)]))));
    world.run(2 * HOUR);
    assert_eq!(world.swap.started(), 0);
    world.may_start = true;
    world.is_online = false;
    world.run(2 * HOUR);
    assert_eq!(world.swap.started(), 0);
}

#[test]
fn one_that_is_not_there_fails_hangs_or_says_something_else_changes_nothing() {
    let failed = PlatformError::Failed {
        what: "asking another program",
        code: Some(1),
    };
    let odd = r#"{"accounts":[{"number":"two","loginExpiresAt":"soon"},7]}"#;
    let all = [
        None,
        Some(Err(failed)),
        Some(Err(PlatformError::TooSlow)),
        Some(Ok("Traceback (most recent call last):".to_owned())),
        Some(Ok(odd.to_owned())),
        Some(Ok(String::new())),
    ];
    for said in all {
        let mut world = World::new();
        parked_on_a_mac(&mut world);
        let says = world.says.len();
        world.swap.says(said.clone());
        world.run(30 * MINUTE);
        assert_eq!(
            world.swap.started(),
            usize::from(said.is_some()),
            "{said:?}"
        );
        assert_eq!(globex(&world).ends, UtcMs(NOW + 2 * DAY), "{said:?}");
        // Without a word.
        assert_eq!(world.says.len(), says, "{said:?}: {:?}", world.says);
    }
}
