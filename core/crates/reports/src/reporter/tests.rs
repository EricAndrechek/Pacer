use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use pacer_ports::NetworkError;
use pacer_ports::testing::ManualClock;
use serde_json::Value;

use super::*;
use crate::notes::{Ran, note};
use crate::problem::Problem;
use crate::testing::{Folder, a_crash, a_daily, a_feedback, a_machine, a_problem, a_version};
use crate::words::{ClaudeModel, PauseEnd, Plan};

const MINUTE: i64 = 60 * 1000;
const HOUR: i64 = 60 * MINUTE;
/// 2026-12-19, at noon in the only zone there is here.
const START: UtcMs = UtcMs(1_797_681_600_000);

/// A number after the other, which is as good as by chance for what is looked at here.
fn random() -> io::Result<[u8; 16]> {
    static GIVEN: AtomicU64 = AtomicU64::new(1);
    let number = GIVEN.fetch_add(1, Ordering::Relaxed).to_le_bytes();
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&number);
    Ok(bytes)
}

type Answered = Result<Reply, NetworkError>;

fn says(status: u16) -> Answered {
    Ok(Reply {
        status,
        headers: vec![],
        body: vec![],
    })
}

/// The two services. They take everything once they gave all of their answers.
#[derive(Default)]
struct Servers {
    sentry: Mutex<VecDeque<Answered>>,
    posthog: Mutex<VecDeque<Answered>>,
    got: Mutex<Vec<(String, String)>>,
    /// Called while a message is on its way.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Post for Servers {
    fn post(&self, letter: &Letter<'_>) -> Answered {
        let body = String::from_utf8(letter.body.to_vec()).unwrap();
        self.got.lock().unwrap().push((letter.url.to_owned(), body));
        if let Some(meanwhile) = self.meanwhile.lock().unwrap().take() {
            meanwhile();
        }
        let answers = match letter.url.contains("sentry") {
            true => &self.sentry,
            false => &self.posthog,
        };
        let answer = answers.lock().unwrap().pop_front();
        answer.unwrap_or_else(|| says(200))
    }
}

impl Servers {
    fn sentry_says(&self, answers: impl IntoIterator<Item = Answered>) {
        self.sentry.lock().unwrap().extend(answers);
    }

    fn posthog_says(&self, answers: impl IntoIterator<Item = Answered>) {
        self.posthog.lock().unwrap().extend(answers);
    }

    /// What came since the last time, by where to.
    fn got(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.got.lock().unwrap())
    }

    fn count(&self) -> usize {
        self.got().len()
    }
}

struct Known {
    counted: RefCell<Tally>,
    is_open: bool,
}

impl Knows for Known {
    fn today(&self, now: UtcMs) -> Day {
        pacer_domain::Zone::utc().day_of(now)
    }

    fn counted(&self) -> Tally {
        self.counted.take()
    }

    fn daily(&self, day: Day) -> Option<Daily> {
        self.is_open.then(|| Daily { day, ..a_daily() })
    }
}

struct Place {
    folder: Folder,
    clock: ManualClock,
    servers: Servers,
    known: Known,
    to: Where,
}

impl Place {
    fn new() -> Self {
        Self {
            folder: Folder::new(),
            clock: ManualClock::at(START),
            servers: Servers::default(),
            known: Known {
                counted: RefCell::new(started()),
                is_open: true,
            },
            to: Where {
                sentry: Sentry::read("https://abc@sentry.example/1"),
                posthog: PostHog::read("phc_abc", "https://posthog.example"),
            },
        }
    }

    fn reporter(&self) -> Reporter<'_> {
        Reporter {
            teller: Teller {
                to: self.to.clone(),
                version: a_version(),
                machine: a_machine(),
                waits_for_app: false,
                home: "/home/alice".to_owned(),
            },
            kept: self.kept(),
            clock: &self.clock,
            post: &self.servers,
            random,
            knows: &self.known,
            settling_ms: SETTLING_MS,
            written: None,
        }
    }

    fn kept(&self) -> Kept {
        Kept::new(self.folder.to_path_buf())
    }

    fn note(&self, what: &Note) {
        note(&self.folder, what).unwrap();
    }

    fn crash(&self) {
        let at = self.clock.now();
        self.note(&Note::Crash(Crash { at, ..a_crash() }));
    }

    fn later(&self, time: i64) {
        self.clock.set(UtcMs(self.clock.now().0 + time));
    }

    fn turn(&self, crashes: bool, usage: bool) {
        let consent = Consent { crashes, usage };
        consent.write(&self.folder).unwrap();
    }
}

fn id_of(letter: &str) -> String {
    let event = letter.lines().nth(2).unwrap_or(letter);
    let event: Value = serde_json::from_str(event).unwrap();
    let id = event["event_id"].as_str();
    id.unwrap_or_else(|| event["batch"][0]["uuid"].as_str().unwrap())
        .to_owned()
}

fn who(letter: &str) -> String {
    let event = letter.lines().nth(2).unwrap_or(letter);
    let event: Value = serde_json::from_str(event).unwrap();
    let id = event["user"]["id"].as_str();
    let of_usage = &event["batch"][0]["properties"]["distinct_id"];
    id.unwrap_or_else(|| of_usage.as_str().unwrap()).to_owned()
}

#[test]
fn a_crash_is_sent_once_and_by_nobody_twice() {
    let place = Place::new();
    place.crash();
    let mut reporter = place.reporter();
    reporter.look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "https://sentry.example/api/1/envelope/");
    reporter.look().unwrap();
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 0);
}

/// The program in the Mac app, before the app has carried its own switches: nothing goes, and
/// what came meanwhile is not told later.
#[test]
fn in_the_app_nothing_is_sent_before_the_app_has_carried_its_switches() {
    let place = Place::new();
    place.crash();
    let mut reporter = place.reporter();
    reporter.teller.waits_for_app = true;
    place.later(SETTLING_MS + HOUR);
    reporter.look().unwrap();
    assert_eq!(place.servers.count(), 0);
    assert!(place.kept().look().waiting.is_empty());
    crate::consent::carry(&place.folder).unwrap();
    place.crash();
    reporter.look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains("sentry"));
}

#[test]
fn what_somebody_says_goes_with_the_crash_reports_and_has_a_number_a_day() {
    let place = Place::new();
    let said = Note::Feedback(a_feedback());
    place.turn(false, true);
    place.note(&said);
    place.reporter().look().unwrap();
    let is_of_sentry = |(url, _): &(String, String)| url.contains("sentry");
    assert!(!place.servers.got().iter().any(is_of_sentry));
    place.turn(true, true);
    for _ in 0..30 {
        place.note(&said);
    }
    place.reporter().look().unwrap();
    let got = place.servers.got();
    let got: Vec<_> = got.into_iter().filter(is_of_sentry).collect();
    assert_eq!(got.len(), 20);
    assert!(got[0].1.contains("\"type\":\"feedback\""), "{}", got[0].1);
    assert!(!place.kept().look().takes_feedback(0, place.clock.now()));
    place.later(24 * HOUR);
    let state = place.kept().look();
    assert!(state.takes_feedback(19, place.clock.now()));
    assert!(!state.takes_feedback(20, place.clock.now()));
}

#[test]
fn a_day_is_told_once_after_pacer_settled_in() {
    let place = Place::new();
    let mut reporter = place.reporter();
    reporter.look().unwrap();
    place.later(SETTLING_MS - 1);
    reporter.look().unwrap();
    assert_eq!(place.servers.count(), 0);
    place.later(1);
    reporter.look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "https://posthog.example/batch/");
    let body: Value = serde_json::from_str(&got[0].1).unwrap();
    assert_eq!(body["api_key"], "phc_abc");
    let events = body["batch"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0]["properties"]["day"], "2026-12-18");
    assert_eq!(events[0]["properties"]["daemon_starts"], 1);
    // The next one when that day is over, and one a day from then on.
    for hours in 1..=24 * 4 {
        place.later(HOUR);
        reporter.look().unwrap();
        let count = place.servers.count();
        assert!(count <= 1, "{hours}");
        if count == 1 {
            assert!(hours >= 12, "{hours}");
        }
    }
    let state = place.kept().look();
    assert!(state.has_told(Day(20_809)), "{state:?}");
}

#[test]
fn days_are_told_one_after_the_other_and_none_is_left_out() {
    let place = Place::new();
    let mut reporter = place.reporter();
    let mut told = vec![];
    for _ in 0..24 * 10 {
        reporter.look().unwrap();
        for (_, letter) in place.servers.got() {
            let body: Value = serde_json::from_str(&letter).unwrap();
            let day = &body["batch"][0]["properties"]["day"];
            told.push(day.as_str().unwrap().to_owned());
        }
        place.later(HOUR);
    }
    let days = (18..=28).map(|day| format!("2026-12-{day}"));
    assert_eq!(told, days.collect::<Vec<_>>());
}

#[test]
fn without_an_open_store_no_day_is_told() {
    let mut place = Place::new();
    place.known.is_open = false;
    let mut reporter = place.reporter();
    reporter.look().unwrap();
    place.later(SETTLING_MS);
    reporter.look().unwrap();
    assert_eq!(place.servers.count(), 0);
    drop(reporter);
    place.known.is_open = true;
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 1);
}

#[test]
fn a_server_that_cannot_is_asked_again_with_a_growing_pause_and_the_same_id() {
    let place = Place::new();
    place.crash();
    let no = || Err(NetworkError::Unreachable);
    place
        .servers
        .sentry_says([no(), says(503), says(302), says(429), no(), no()]);
    let mut reporter = place.reporter();
    let mut asked = vec![];
    for minute in 0..=300 {
        reporter.look().unwrap();
        for (url, letter) in place.servers.got() {
            if url.contains("sentry") {
                asked.push((minute, id_of(&letter)));
            }
        }
        place.later(MINUTE);
    }
    let times: Vec<_> = asked.iter().map(|(minute, _)| *minute).collect();
    assert_eq!(times, [0, 5, 15, 35, 75, 135, 195]);
    assert!(asked.iter().all(|(_, id)| *id == asked[0].1));
}

#[test]
fn a_server_can_say_how_long_to_wait() {
    let place = Place::new();
    place.crash();
    place.servers.sentry_says([Ok(Reply {
        status: 429,
        headers: vec![("Retry-After".to_owned(), "7200".to_owned())],
        body: vec![],
    })]);
    let mut reporter = place.reporter();
    reporter.look().unwrap();
    place.later(2 * HOUR - 1);
    let is_of_sentry = |got: Vec<(String, _)>| got.iter().any(|(url, _)| url.contains("sentry"));
    reporter.look().unwrap();
    assert!(is_of_sentry(place.servers.got()));
    reporter.look().unwrap();
    assert!(!is_of_sentry(place.servers.got()));
    place.later(1);
    reporter.look().unwrap();
    assert!(is_of_sentry(place.servers.got()));
}

#[test]
fn what_a_server_will_never_want_is_not_sent_again() {
    for status in [400, 403, 413] {
        let place = Place::new();
        place.crash();
        place.servers.sentry_says([says(status)]);
        place.reporter().look().unwrap();
        place.later(HOUR);
        place.reporter().look().unwrap();
        let got = place.servers.got();
        let crashes = got.iter().filter(|(url, _)| url.contains("sentry"));
        assert_eq!(crashes.count(), 1, "{status}");
    }
}

#[test]
fn one_server_that_is_gone_does_not_keep_the_other_from_anything() {
    let place = Place::new();
    place.reporter().look().unwrap();
    place.later(SETTLING_MS);
    place.crash();
    place.servers.sentry_says([Err(NetworkError::Unreachable)]);
    place.reporter().look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 2);
    assert!(got[0].0.contains("sentry") && got[1].0.contains("posthog"));
}

#[test]
fn ended_between_sending_and_writing_it_down_repeats_it_once_with_the_same_id() {
    let place = Place::new();
    place.crash();
    // The state as it is while the message is under way is what the next daemon finds.
    let file = place.folder.join("state.json");
    let then = std::sync::Arc::new(Mutex::new(vec![]));
    let (from, to) = (file.clone(), then.clone());
    let keep = move || *to.lock().unwrap() = std::fs::read(from).unwrap();
    *place.servers.meanwhile.lock().unwrap() = Some(Box::new(keep));
    place.reporter().look().unwrap();
    let first = place.servers.got();
    std::fs::write(&file, &*then.lock().unwrap()).unwrap();
    // Not at once, or one that falls over each time would send it each time.
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 0);
    place.later(5 * MINUTE);
    place.reporter().look().unwrap();
    let again = place.servers.got();
    assert_eq!(again.len(), 1);
    assert_eq!(id_of(&first[0].1), id_of(&again[0].1));
    place.later(HOUR);
    place.reporter().look().unwrap();
    assert!(
        !place
            .servers
            .got()
            .iter()
            .any(|(url, _)| url.contains("sentry"))
    );
}

#[test]
fn a_crash_loop_sends_ten_a_day_and_counts_the_rest() {
    let place = Place::new();
    for _ in 0..100 {
        place.crash();
        place.reporter().look().unwrap();
        place.later(5 * 1000);
    }
    let crashes = |got: Vec<(String, String)>| {
        got.into_iter()
            .filter(|(url, _)| url.contains("sentry"))
            .count()
    };
    assert_eq!(crashes(place.servers.got()), 10);
    place.later(24 * HOUR);
    place.crash();
    place.reporter().look().unwrap();
    let got = place.servers.got();
    let daily = got.iter().find(|(url, _)| url.contains("posthog")).unwrap();
    let daily: Value = serde_json::from_str(&daily.1).unwrap();
    assert_eq!(daily["batch"][0]["properties"]["crashes"], 101);
    assert_eq!(crashes(got), 1);
}

#[test]
fn a_kind_of_problem_is_told_once_a_day() {
    let place = Place::new();
    let problem = Note::Problem(a_problem());
    let problems = |place: &Place| {
        let got = place.servers.got();
        got.iter().filter(|(url, _)| url.contains("sentry")).count()
    };
    for _ in 0..5 {
        place.note(&problem);
        place.reporter().look().unwrap();
    }
    assert_eq!(problems(&place), 1);
    place.later(24 * HOUR);
    place.note(&problem);
    place.reporter().look().unwrap();
    assert_eq!(problems(&place), 1);
}

fn unpriced(model: &str) -> Note {
    let mut noticed = a_problem();
    noticed.problem = Problem::UnpricedModel {
        model: ClaudeModel::read(model).unwrap(),
    };
    Note::Problem(noticed)
}

#[test]
fn a_model_without_a_price_is_told_once_ever_and_each_model_has_its_own() {
    let place = Place::new();
    let told = |place: &Place| {
        let got = place.servers.got();
        let sentry = got.iter().filter(|(url, _)| url.contains("sentry"));
        sentry.map(|(_, body)| body.clone()).collect::<Vec<_>>()
    };
    for _ in 0..3 {
        place.note(&unpriced("claude-opus-5-6"));
        place.reporter().look().unwrap();
    }
    let first = told(&place);
    assert_eq!(first.len(), 1);
    assert!(first[0].contains(r#""fingerprint":["unpriced-model","claude-opus-5-6"]"#));
    assert!(first[0].contains("Model has no price"));
    // Another model on the same day is another issue; the first, days later, is none.
    place.note(&unpriced("claude-sonnet-5-6"));
    place.reporter().look().unwrap();
    place.later(10 * 24 * HOUR);
    place.note(&unpriced("claude-opus-5-6"));
    place.reporter().look().unwrap();
    let more = told(&place);
    assert_eq!(more.len(), 1);
    assert!(more[0].contains(r#""unpriced-model","claude-sonnet-5-6""#));
}

#[test]
fn a_model_without_a_price_is_not_told_with_crash_reports_off_and_is_later() {
    let place = Place::new();
    place.turn(false, true);
    place.note(&unpriced("claude-opus-5-6"));
    place.reporter().look().unwrap();
    assert_eq!(
        place
            .servers
            .got()
            .iter()
            .filter(|(url, _)| url.contains("sentry"))
            .count(),
        0
    );
    place.turn(true, true);
    place.note(&unpriced("claude-opus-5-6"));
    place.reporter().look().unwrap();
    assert_eq!(
        place
            .servers
            .got()
            .iter()
            .filter(|(url, _)| url.contains("sentry"))
            .count(),
        1
    );
}

#[test]
fn each_switch_turns_its_own_off_and_both_turn_off_everything() {
    for (crashes, usage, expected) in [
        (true, true, vec!["sentry", "posthog"]),
        (true, false, vec!["sentry"]),
        (false, true, vec!["posthog"]),
        (false, false, vec![]),
    ] {
        let place = Place::new();
        place.turn(crashes, usage);
        place.crash();
        place.reporter().look().unwrap();
        place.later(SETTLING_MS);
        place.reporter().look().unwrap();
        let got = place.servers.got();
        assert_eq!(got.len(), expected.len(), "{crashes} {usage}");
        for ((url, _), name) in got.iter().zip(expected) {
            assert!(url.contains(name));
        }
    }
}

#[test]
fn turning_it_off_deletes_what_waits_and_turning_it_on_begins_anew() {
    let place = Place::new();
    let no = || Err(NetworkError::Unreachable);
    place.servers.sentry_says([no()]);
    place.servers.posthog_says([no()]);
    place.reporter().look().unwrap();
    place.later(SETTLING_MS);
    place.crash();
    place.reporter().look().unwrap();
    let got = place.servers.got();
    let before = who(&got[0].1);
    assert_eq!(before, who(&got[1].1));
    assert_eq!(place.kept().look().waiting.len(), 2);

    place.turn(true, false);
    place.note(&Note::Pause(PauseEnd::of("reset")));
    place.reporter().look().unwrap();
    let state = place.kept().look();
    assert_eq!(state.waiting.len(), 1);
    assert_eq!((state.id, state.tally.pauses.len()), (None, 0));

    place.turn(true, true);
    place.later(HOUR);
    place.reporter().look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 2);
    assert_ne!(who(&got[0].1), before);
    assert_eq!(who(&got[0].1), who(&got[1].1));

    place.turn(false, false);
    place.crash();
    place.reporter().look().unwrap();
    let state = place.kept().look();
    assert!(state.waiting.is_empty() && state.id.is_none() && state.since.is_none());
}

#[test]
fn a_switch_that_is_turned_while_one_is_under_way_holds_back_the_next() {
    let place = Place::new();
    place.crash();
    place.crash();
    let folder = place.folder.to_path_buf();
    let off = move || Consent::NONE.write(&folder).unwrap();
    *place.servers.meanwhile.lock().unwrap() = Some(Box::new(off));
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 1);
}

#[test]
fn a_build_without_addresses_sends_nothing_and_keeps_nothing() {
    let mut place = Place::new();
    place.to = Where::default();
    place.crash();
    place.reporter().look().unwrap();
    place.later(SETTLING_MS);
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 0);
    assert!(place.kept().look().waiting.is_empty());
}

#[test]
fn what_cannot_be_written_down_is_not_sent() {
    let place = Place::new();
    place.crash();
    // As on a full disk: the new file cannot be made.
    std::fs::create_dir(place.folder.join("state.new")).unwrap();
    assert!(place.reporter().look().is_err());
    assert_eq!(place.servers.count(), 0);
    std::fs::remove_dir(place.folder.join("state.new")).unwrap();
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 1);
}

#[test]
fn a_clock_that_was_wrong_stops_nothing_for_long() {
    let place = Place::new();
    place.later(400 * 24 * HOUR);
    place.servers.sentry_says([Err(NetworkError::Unreachable)]);
    place.reporter().look().unwrap();
    place.later(SETTLING_MS);
    place.reporter().look().unwrap();
    place.crash();
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 2);
    // Somebody sets it right.
    place.clock.set(START);
    place.crash();
    place.reporter().look().unwrap();
    let got = place.servers.got();
    assert!(
        got.iter().any(|(url, _)| url.contains("posthog")),
        "{got:?}"
    );
    assert!(got.iter().any(|(url, _)| url.contains("sentry")), "{got:?}");
}

#[test]
fn a_damaged_file_begins_anew() {
    let place = Place::new();
    place.crash();
    std::fs::write(place.folder.join("state.json"), "{\"taken\":").unwrap();
    place.reporter().look().unwrap();
    assert_eq!(place.servers.count(), 1);
}

#[test]
fn runs_and_pauses_are_in_the_day_they_are_told_in_and_no_other() {
    let place = Place::new();
    place.reporter().look().unwrap();
    let gate = |exit| {
        Note::Ran(Ran {
            command: Command::of("gate"),
            exit,
            ms: Some(12),
        })
    };
    [gate(0), gate(10), Note::Pause(PauseEnd::of("reset"))]
        .iter()
        .for_each(|note| place.note(note));
    place.later(SETTLING_MS);
    place.reporter().look().unwrap();
    let properties = |got: Vec<(String, String)>| {
        let body: Value = serde_json::from_str(&got[0].1).unwrap();
        body["batch"][0]["properties"].clone()
    };
    let first = properties(place.servers.got());
    assert_eq!(first["commands"]["gate"]["10"], 1);
    assert_eq!(first["pauses"]["made"], 1);
    assert_eq!(first["pauses"]["ended"]["reset"], 1);
    assert_eq!(first["times_ms"]["gate"]["half"], 16);
    place.later(24 * HOUR);
    place.reporter().look().unwrap();
    let second = properties(place.servers.got());
    assert_eq!(second["commands"], serde_json::json!({}));
    assert_eq!(second["pauses"]["made"], 0);
}

#[test]
fn a_marker_in_every_text_there_is_gets_nowhere() {
    let place = Place::new();
    // What a newer version, or somebody's editor, may have left in the files.
    let mut crash = serde_json::to_value(a_crash()).unwrap();
    for field in ["command", "thread", "wrong"] {
        crash[field] = "Acme-marker".into();
    }
    let noted = serde_json::json!({ "crash": crash }).to_string();
    let ran = r#"{"ran":{"command":"Acme-marker","exit":1}}"#;
    let lines = format!("{noted}\n{ran}\nAcme-marker\n");
    std::fs::write(place.folder.join("noted.jsonl"), lines).unwrap();
    let plans = [Plan::of("Acme-marker")];
    assert!(plans[0].is_other());
    place.reporter().look().unwrap();
    place.later(SETTLING_MS);
    place.reporter().look().unwrap();
    let got = place.servers.got();
    assert_eq!(got.len(), 2);
    for (_, letter) in got {
        assert!(!letter.contains("Acme"), "{letter}");
        assert!(!letter.contains("acme"), "{letter}");
        assert!(!letter.contains("alice"), "{letter}");
    }
}

#[test]
fn only_one_daemon_sends() {
    let folder = Folder::new();
    let first = only_one(&folder).unwrap();
    assert!(first.is_some());
    assert!(only_one(&folder).unwrap().is_none());
    drop(first);
    assert!(only_one(&folder).unwrap().is_some());
}

#[test]
fn a_daemon_that_ended_early_is_told_before_anything_else() {
    let place = Place::new();
    assert!(!is_falling_over(&place.folder));
    place.crash();
    assert!(!is_falling_over(&place.folder));
    place.note(&Note::Crash(Crash {
        after: 2,
        ..a_crash()
    }));
    assert!(is_falling_over(&place.folder));
    place
        .servers
        .sentry_says([says(200), Err(NetworkError::Unreachable)]);
    place.reporter().look().unwrap();
    assert!(is_falling_over(&place.folder));
    place.later(HOUR);
    place.reporter().look().unwrap();
    assert!(!is_falling_over(&place.folder));
}
