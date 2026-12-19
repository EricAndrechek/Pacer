use super::*;
use crate::testing::{HOUR, NOW, feed, release};
use crate::{target, version::Version};

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

fn ask(feed: &Feed, running: &str, asked: Asked) -> Choice {
    choose(feed, version(running), &target(), "machine", NOW, asked)
}

fn taken(choice: &Choice) -> Option<String> {
    match choice {
        Choice::Take { version, .. } => Some(version.to_string()),
        _ => None,
    }
}

#[test]
fn the_newest_that_is_newer() {
    let feed = feed(vec![release("0.3.0", "", b""), release("0.2.0", "", b"")]);
    for asked in [Asked::ByPerson, Asked::ByItself] {
        assert_eq!(taken(&ask(&feed, "0.1.0", asked)).unwrap(), "0.3.0");
        assert_eq!(taken(&ask(&feed, "0.2.0", asked)).unwrap(), "0.3.0");
        for running in ["0.3.0", "0.4.0"] {
            let newest = Choice::Newest { pulled: false };
            assert_eq!(ask(&feed, running, asked), newest, "never an older one");
        }
    }
}

#[test]
fn a_pulled_one_is_given_to_nobody_and_taken_from_nobody() {
    let mut feed = feed(vec![release("0.3.0", "", b""), release("0.2.0", "", b"")]);
    feed.releases[0].pulled = true;
    assert_eq!(
        taken(&ask(&feed, "0.1.0", Asked::ByPerson)).unwrap(),
        "0.2.0"
    );
    assert_eq!(
        ask(&feed, "0.2.0", Asked::ByPerson),
        Choice::Newest { pulled: false }
    );
    assert_eq!(
        ask(&feed, "0.3.0", Asked::ByPerson),
        Choice::Newest { pulled: true }
    );
}

#[test]
fn an_old_version_goes_by_the_one_in_between() {
    let mut feed = feed(vec![release("2.0.0", "", b""), release("1.5.0", "", b"")]);
    feed.releases[0].minimum = Some(version("1.5.0"));
    feed.releases[1].minimum = Some(version("1.0.0"));
    for (running, takes) in [("1.5.0", "2.0.0"), ("1.4.9", "1.5.0"), ("1.0.0", "1.5.0")] {
        assert_eq!(taken(&ask(&feed, running, Asked::ByItself)).unwrap(), takes);
    }
    assert_eq!(
        ask(&feed, "0.9.0", Asked::ByPerson),
        Choice::TooOld {
            newest: version("2.0.0")
        }
    );
}

#[test]
fn a_rollout_reaches_each_machine_in_its_turn() {
    let mut feed = feed(vec![release("0.3.0", "", b""), release("0.2.0", "", b"")]);
    feed.releases[0].published = NOW;
    feed.releases[0].rollout_hours = 24;
    let turn = feed.releases[0].turn("machine");
    assert!(turn > NOW && turn.0 < NOW.0 + 24 * HOUR);
    let at =
        |now, running, asked| choose(&feed, version(running), &target(), "machine", now, asked);

    assert_eq!(
        taken(&at(NOW, "0.1.0", Asked::ByItself)).unwrap(),
        "0.2.0",
        "until then the one before"
    );
    assert_eq!(
        at(NOW, "0.2.0", Asked::ByItself),
        Choice::NotYet {
            version: version("0.3.0"),
            turn
        }
    );
    assert_eq!(taken(&at(turn, "0.2.0", Asked::ByItself)).unwrap(), "0.3.0");
    assert_eq!(taken(&at(NOW, "0.2.0", Asked::ByPerson)).unwrap(), "0.3.0");
}

#[test]
fn a_release_without_a_build_for_this_machine_is_none() {
    let mut feed = feed(vec![release("0.3.0", "", b""), release("0.2.0", "", b"")]);
    let build = feed.releases[0].builds.remove(&target()).unwrap();
    feed.releases[0]
        .builds
        .insert("linux-riscv64".into(), build);
    assert_eq!(
        taken(&ask(&feed, "0.1.0", Asked::ByPerson)).unwrap(),
        "0.2.0"
    );
    assert_eq!(
        ask(&feed, "0.2.0", Asked::ByPerson),
        Choice::Newest { pulled: false }
    );
}
