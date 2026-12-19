//! Whose the session is that another program went on with.

use super::*;

/// The program that asks began so many minutes ago, with the login of `account`.
fn asks(world: &World, ago: i64, account: Option<&str>) -> Session {
    let began = Began {
        at: UtcMs(NOON - ago * MINUTE),
        login: account.map(|account| AccountId::in_realm("acme.com", account)),
    };
    let session = world.ask(|asked| {
        let began = Some(&began);
        Asked { began, ..asked }.session("s1")
    });
    session.unwrap()
}

fn whose(session: &Session) -> (&str, Vec<&str>, Option<&str>) {
    let others = session.may_still_bill.iter().map(String::as_str);
    let account = session.account.as_deref().unwrap();
    (account, others.collect(), session.before.as_deref())
}

/// `s1` was heard on Acme 40 minutes ago, when the machine was signed in to it.
fn at_work() -> World {
    World::new([
        of("acme", day(40, 99.0, "s1")).into(),
        of("globex", day(35, 5.0, "s2")).into(),
        link(300, "acme", None),
        link(240, "acme", Some("s1")),
    ])
}

#[test]
fn it_has_the_login_that_it_began_with() {
    let world = at_work();
    assert_eq!(
        whose(&asks(&world, 10, Some("acme"))),
        ("acme", vec![], None)
    );
    world.learn([moved(20, "globex", None, Evidence::LoginFile)]);
    // A session that goes on can still be on the one before.
    let goes_on = world.session("s1");
    assert_eq!(whose(&goes_on), ("globex", vec!["acme"], None));
    let resumed = asks(&world, 10, Some("globex"));
    assert_eq!(whose(&resumed), ("globex", vec![], None));
    assert_eq!(resumed.since, Some(UtcMs(NOON - 20 * MINUTE)));

    // Also where nobody told of the new login yet.
    let resumed = asks(&at_work(), 10, Some("globex"));
    assert_eq!(
        (whose(&resumed), resumed.since),
        (("globex", vec![], None), None)
    );
}

#[test]
fn it_is_judged_as_before_where_nothing_tells_which_it_has() {
    let world = at_work();
    let resumed = asks(&world, 10, None);
    assert_eq!(whose(&resumed), ("acme", vec![], Some("acme")));
    world.learn([moved(20, "globex", None, Evidence::LoginFile)]);
    let resumed = asks(&world, 10, None);
    assert_eq!(whose(&resumed), ("globex", vec!["acme"], Some("acme")));
    // Somebody of whom no limit is known: with none there is nothing to stop for.
    let resumed = asks(&world, 10, Some("initech"));
    assert_eq!(whose(&resumed), ("globex", vec!["acme"], Some("acme")));
    // All that is known of somebody is over.
    let over = LimitReading {
        resets: Some(UtcMs(NOON - MINUTE)),
        ..day(30, 99.0, "s4")
    };
    world.learn([of("initech", over).into()]);
    let resumed = asks(&world, 10, Some("initech"));
    assert_eq!(whose(&resumed), ("globex", vec!["acme"], Some("acme")));
}

/// It can have begun with one login and go on while another comes.
#[test]
fn a_login_that_comes_while_it_works_leaves_it_in_doubt() {
    let world = at_work();
    world.learn([
        moved(30, "globex", None, Evidence::LoginFile),
        of("initech", day(15, 5.0, "s3")).into(),
        moved(8, "initech", None, Evidence::LoginFile),
    ]);
    let resumed = asks(&world, 10, Some("globex"));
    assert_eq!(whose(&resumed), ("initech", vec!["globex"], None));
}

#[test]
fn what_it_heard_itself_counts_more() {
    let world = at_work();
    world.learn([link(5, "acme", Some("s1"))]);
    let resumed = asks(&world, 10, Some("globex"));
    assert_eq!(whose(&resumed), ("acme", vec![], None));
}
