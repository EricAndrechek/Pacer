//! Which model a session runs: the one that its own thread asked last.

use pacer_domain::Request;

use super::*;

/// How this agent says that a request was not the session's own.
pub fn marks() -> [Mark; 2] {
    [("aside", true.into()), ("kind", "helper".into())]
}

fn asked(id: &str, ago: i64, model: &str) -> Request {
    request(id, NOON - ago * MINUTE, model, "/work/acme")
}

fn own(id: &str, ago: i64, model: &str) -> Fact {
    asked(id, ago, model).into()
}

fn of_helper(id: &str, ago: i64, model: &str, nth: usize) -> Fact {
    let mut request = asked(id, ago, model);
    let (name, value) = marks()[nth].clone();
    request.extras.set(&agent(), name, value);
    request.into()
}

/// The session was told of its limits so long ago.
fn told(ago: i64) -> Fact {
    day(ago, 40.0, "s1").into()
}

/// What it runs now, and what it was last seen on.
fn runs(facts: impl IntoIterator<Item = Fact>) -> (Vec<String>, Option<String>) {
    let its = World::new(facts).session("s1");
    (its.models, its.last_model)
}

/// The same where nobody knows how the agent marks what helpers ask.
fn runs_unmarked(facts: impl IntoIterator<Item = Fact>) -> (Vec<String>, Option<String>) {
    let world = World::new(facts);
    let its = world.ask_knowing(&[], |asked| asked.session("s1")).unwrap();
    (its.models, its.last_model)
}

fn now(models: &[&str]) -> (Vec<String>, Option<String>) {
    (models.iter().map(|it| (*it).to_owned()).collect(), None)
}

fn last(model: &str) -> (Vec<String>, Option<String>) {
    (vec![], Some(model.to_owned()))
}

#[test]
fn what_helpers_run_is_not_what_the_session_runs() {
    for nth in 0..marks().len() {
        let with_helper = [
            told(0),
            own("1", 1, "large"),
            of_helper("2", 0, "small", nth),
        ];
        assert_eq!(runs(with_helper.clone()), now(&["large"]));
        // Of another agent nobody can say which of the two asks.
        assert_eq!(runs_unmarked(with_helper), now(&["small", "large"]));
    }
}

/// Issue 908: for a quarter of an hour it was said to run both.
#[test]
fn a_model_that_was_just_chosen_is_the_only_one() {
    let chosen = [told(0), own("1", 6, "small"), own("2", 0, "large")];
    assert_eq!(runs(chosen), now(&["large"]));
}

/// Its own thread waits for a tool, for an hour, and helpers go on.
#[test]
fn a_session_whose_helpers_work_was_last_seen_on_its_own_model() {
    let mut facts = vec![told(0), own("1", 60, "large")];
    facts.extend((0..60).map(|ago| of_helper(&format!("h{ago}"), ago, "small", 0)));
    // What a wait went by before it could tell them apart stays, beside what the session's is.
    let expected = (vec!["small".to_owned()], Some("large".to_owned()));
    assert_eq!(runs(facts.clone()), expected);
    // Until its next request is stored.
    facts.push(own("2", 0, "large"));
    assert_eq!(runs(facts), now(&["large"]));
    // Not for longer than its own requests are known up to: here one answer came since.
    let behind = [told(0), own("1", 5, "large"), of_helper("2", 4, "small", 1)];
    assert_eq!(runs(behind), last("large"));
}

/// Until a request of now tells what it runs: it was quiet, and the one that asks is stored
/// seconds later. The store has it before any transcript is read again, as when the daemon begins.
#[test]
fn a_session_that_was_quiet_ran_this_when_it_was_last_at_work() {
    let before = || own("1", 200, "small");
    // An hour of quiet, and then ten days.
    assert_eq!(runs([before(), own("2", 65, "large")]), last("large"));
    assert_eq!(runs([own("1", 10 * 24 * 60, "large")]), last("large"));
    // It was told of limits just now, and its last request that is stored is older.
    let behind = [told(0), before(), own("2", 5, "large")];
    assert_eq!(runs(behind), last("large"));
    // Its helpers ended after it did.
    let ended = [own("1", 70, "large"), of_helper("2", 40, "small", 0)];
    assert_eq!(runs(ended), last("large"));
}

/// Then it is as if nothing told them apart: helpers alone, or a store that was filled from
/// another program's, which did not keep that.
#[test]
fn a_session_of_which_nobody_knows_its_own_thread_ran_what_anybody_asked() {
    let helper = |id: &str, ago: i64, model: &str| of_helper(id, ago, model, 0);
    let old = |id: &str, ago: i64, model: &str| {
        Fact::from(Request {
            source: SourceId::new("old-store"),
            ..asked(id, ago, model)
        })
    };
    for of in [helper, old] {
        let both = [told(0), of("1", 6, "small"), of("2", 0, "large")];
        assert_eq!(runs(both), now(&["large", "small"]));
        assert_eq!(runs([of("1", 90, "large")]), last("large"));
        let one_since = [of("1", 200, "small"), of("2", 90, "large")];
        assert_eq!(runs(one_since), last("large"));
        // Of several that it was last seen on, every limit has to count.
        let several = [of("1", 91, "small"), of("2", 90, "large")];
        assert_eq!(runs(several), now(&[]));
    }
    // One that says whose it is counts more than any before it that does not.
    let resumed = [told(0), old("1", 6, "small"), own("2", 0, "large")];
    assert_eq!(runs(resumed), now(&["large"]));
}

/// For who goes by that alone: however long ago it was, and never by a request of which nobody
/// knows whose it is.
#[test]
fn only_its_own_thread_says_what_that_asked_last() {
    let own_model = |facts: &[Fact]| World::new(facts.to_vec()).session("s1").own_model;
    let helper = of_helper("h", 0, "small", 0);
    for ago in [0, 60, 10 * 24 * 60] {
        let facts = [
            own("0", ago + 1, "small"),
            own("1", ago, "large"),
            helper.clone(),
        ];
        assert_eq!(own_model(&facts).as_deref(), Some("large"), "{ago}");
    }
    assert_eq!(own_model(&[told(0), helper]), None);
    let old = Request {
        source: SourceId::new("old-store"),
        ..asked("1", 90, "large")
    };
    assert_eq!(own_model(&[old.into()]), None);
}

/// Its own request is behind more of its helpers' than anybody goes through. That one of these was
/// the last says nothing, so every limit has to count.
#[test]
fn a_session_with_too_many_helpers_since_was_last_seen_on_nothing() {
    let mut facts = vec![own("1", 200, "large")];
    let wave = 0..=pacer_ports::MOST_OF_HELPERS;
    facts.extend(wave.map(|nth| of_helper(&format!("h{nth}"), 90, "small", 0)));
    assert_eq!(runs(facts.clone()), now(&[]));
    // As before they could be told apart, while they work.
    facts.extend([told(0), of_helper("h", 0, "small", 0)]);
    assert_eq!(runs(facts.clone()), now(&["small"]));
    assert_eq!(World::new(facts).session("s1").own_model, None);
}

#[test]
fn what_a_session_ran_last_is_its_own_work() {
    // The title of a session, which telemetry tells of first.
    let title = |ago: i64| {
        let mut title = request("1", NOON - ago * MINUTE, "small", "");
        title.folder = None;
        Fact::from(title)
    };
    assert_eq!(runs([told(0), title(0)]), now(&[]));
    let work = asked("2", 90, "large");
    assert_eq!(
        runs([told(0), work.clone().into(), title(60)]),
        last("large")
    );
    // Nor is it another session's.
    let mut other = work;
    other.session = Some(SessionId::new("s2"));
    let world = World::new([told(0), other.into()]);
    assert_eq!(world.session("s1").last_model, None);
    assert_eq!(world.ask(|asked| asked.session("s3")), None);
}
