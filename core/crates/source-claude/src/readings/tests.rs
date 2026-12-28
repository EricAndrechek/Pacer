use std::cell::RefCell;

use pacer_domain::{AccountId, AtEnd, Evidence, LimitScope, SessionId, WindowKind};
use serde_json::{Value, json};

use super::*;

/// What the plugin of this repo sends (its own test compares with the same file) and
/// what Claude Code 2.1.353 gave a statusline.
pub const PLUGIN: &str = include_str!("tests/plugin-message.json");
pub const STATUSLINE: &str = include_str!("tests/statusline-input.json");

/// What the plugin sends where it does not see the answers: its test compares this too.
pub const USAGE: &str = include_str!("tests/usage-message.json");

/// When the plugin took its message, and a moment later.
const TAKEN: i64 = 1_797_637_081_785;
const RECEIVED: UtcMs = UtcMs(TAKEN + 40);

const DAY_MS: i64 = 24 * 3_600_000;

/// Reads messages one by one, as they come.
struct Readings(RefCell<Decoder>);

fn readings() -> Readings {
    Readings(RefCell::new(Decoder::new(WriterId::new("w1"), None)))
}

impl Readings {
    fn plugin(&self, message: &[u8], received: UtcMs) -> (Vec<Fact>, Pass) {
        self.read(Origin::Plugin, message, received)
    }

    fn statusline(&self, message: &[u8], received: UtcMs) -> (Vec<Fact>, Pass) {
        self.read(Origin::Statusline, message, received)
    }

    fn read(&self, from: Origin, message: &[u8], at: UtcMs) -> (Vec<Fact>, Pass) {
        let received = Received { at, ahead: None };
        let mut said = Said::default();
        let read = self.0.borrow_mut().read(from, message, received, &mut said);
        assert!(read.is_ok() || said.facts.is_empty());
        (said.facts, said.pass)
    }
}

pub fn limits(facts: &[Fact]) -> Vec<&LimitReading> {
    let limits = facts.iter().filter_map(|fact| match fact {
        Fact::Limit(reading) => Some(reading),
        _ => None,
    });
    limits.collect()
}

fn links(facts: &[Fact]) -> Vec<&AccountLink> {
    let links = facts.iter().filter_map(|fact| match fact {
        Fact::Account(link) => Some(link),
        _ => None,
    });
    links.collect()
}

/// The message of the fixture, changed.
fn plugin(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut message: Value = serde_json::from_str(PLUGIN).unwrap();
    change(&mut message);
    message.to_string().into_bytes()
}

fn statusline(change: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut input: Value = serde_json::from_str(STATUSLINE).unwrap();
    change(&mut input);
    input.to_string().into_bytes()
}

fn by_window<'a>(limits: &[&'a LimitReading], window: &str) -> &'a LimitReading {
    let mut found = limits.iter().filter(|r| r.window.as_str() == window);
    found.next().unwrap()
}

#[test]
fn an_answer_says_whose_limits_they_are_and_how_much_of_each_is_used() {
    let (facts, pass) = readings().plugin(PLUGIN.as_bytes(), RECEIVED);
    assert_eq!(pass, Pass::default());

    let [link] = links(&facts)[..] else { panic!() };
    let account = AccountId::in_realm("anthropic", "11111111-2222-3333-4444-555555555555");
    assert_eq!(link.account.as_ref(), Some(&account));
    assert_eq!(link.evidence, Evidence::Response);
    let session = SessionId::new("5e8a1257-e36c-4ec0-a01c-58cccce46016");
    assert_eq!(link.session.as_ref(), Some(&session));

    let limits = limits(&facts);
    assert_eq!(limits.len(), 4);
    for limit in &limits {
        assert_eq!(limit.at, UtcMs(TAKEN));
        assert_eq!(limit.source.as_str(), "plugin");
        assert_eq!(limit.account.as_ref(), Some(&account));
        assert_eq!(limit.session.as_ref(), Some(&session));
        assert_eq!((limit.step, limit.low_by), (Some(0.01), Some(0.01)));
        assert_eq!(limit.at_end, [AtEnd::Blocked]);
    }
    let hours = by_window(&limits, "five_hour");
    assert_eq!(hours.amount.used_fraction(), Some(0.41));
    assert_eq!(hours.resets, Some(UtcMs(1_797_640_200_000)));
    assert_eq!(hours.kind, WindowKind::Rolling);
    assert_eq!(hours.length_ms, Some(5 * 3_600_000));
    assert_eq!(hours.scope, LimitScope::Account);
    assert_eq!(hours.refusing, Some(false));
    let extra = |name| hours.extras.get(&crate::provider(), name);
    let why = json!("org_level_disabled");
    assert_eq!(extra("overage_disabled_reason"), Some(&why));

    let week = by_window(&limits, "seven_day");
    assert_eq!(week.length_ms, Some(7 * DAY_MS));
    let extra = |name| week.extras.get(&crate::provider(), name);
    assert_eq!(extra("status"), Some(&json!("allowed_warning")));
    assert_eq!(extra("surpassed_threshold"), Some(&json!("0.75")));

    let scoped: Vec<_> = limits
        .iter()
        .filter(|limit| limit.scope == LimitScope::Model)
        .map(|limit| {
            let used = limit.amount.used_fraction();
            (
                limit.scope_of.as_deref(),
                limit.label.as_deref(),
                used,
                limit.refusing,
            )
        })
        .collect();
    let claimed = (
        Some("0123456789ab"),
        Some("claude-haiku-5-5"),
        Some(0.03),
        Some(false),
    );
    let other = (Some("ba9876543210"), None, Some(1.0), Some(true));
    assert_eq!(scoped, [claimed, other]);
}

/// Two requests of two models: the second names the limit that the first only numbered.
#[test]
fn a_numbered_limit_gets_the_name_of_the_model_seen_to_use_it() {
    let source = readings();
    source.plugin(PLUGIN.as_bytes(), RECEIVED);
    let other = plugin(|message| {
        message["model"] = json!("claude-opus-5-5");
        message["limits"]["unified-usage-scopes"] = json!(
            r#"{"claimed":{"usage_scope":"ba9876543210","utilization":0.9},"others":{"0123456789ab":{"utilization":0.04}}}"#
        );
    });
    let (facts, _) = source.plugin(&other, RECEIVED);
    let labels: Vec<_> = limits(&facts)
        .iter()
        .filter(|limit| limit.scope == LimitScope::Model)
        .map(|limit| {
            (
                limit.scope_of.clone().unwrap(),
                limit.label.clone().unwrap(),
            )
        })
        .collect();
    let named = [
        ("ba9876543210".to_owned(), "claude-opus-5-5".to_owned()),
        ("0123456789ab".to_owned(), "claude-haiku-5-5".to_owned()),
    ];
    assert_eq!(labels, named);
}

/// Found on a Mac: "Fable 7%, claude-fable-5-2 6%". An answer to Fable has its limit twice,
/// numbered and as a window of its own.
#[test]
fn the_week_of_the_model_that_was_asked_is_one_limit_under_both_its_names() {
    let told = |change: fn(&mut Value)| {
        let message = plugin(|message| {
            let limits = &mut message["limits"];
            limits["unified-7d_oi-reset"] = json!("1798189200");
            limits["unified-7d_oi-status"] = json!("allowed");
            limits["unified-7d_oi-utilization"] = json!("0.03");
            change(message);
        });
        let (facts, pass) = readings().plugin(&message, RECEIVED);
        assert_eq!(pass, Pass::default());
        facts
    };
    let windows = |facts: &[Fact]| -> Vec<_> {
        let of = |it: &&LimitReading| format!("{} {:?}", it.window, it.amount.used_fraction());
        limits(facts).iter().map(of).collect()
    };
    let without = readings().plugin(PLUGIN.as_bytes(), RECEIVED).0;
    assert_eq!(told(|_| ()), without);

    // What only one of the two says is kept with the other.
    let facts = told(|message| {
        message["limits"]["unified-7d_oi-utilization"] = json!("0.02");
        message["limits"]["unified-7d_oi-status"] = json!("rejected");
        message["limits"]["unified-status"] = json!("rejected");
    });
    assert_eq!(windows(&facts), windows(&without));
    let claimed = limits(&facts)[2];
    assert_eq!(claimed.scope_of.as_deref(), Some("0123456789ab"));
    assert_eq!(claimed.refusing, Some(true));
    let other = claimed.extras.get(&crate::provider(), "7d_oi_utilization");
    assert_eq!(other, Some(&json!("0.02")));

    // Another end is another limit, and without a numbered one it is the only word there is.
    let another_end = told(|message| {
        message["limits"]["unified-7d_oi-reset"] = json!("1798200000");
    });
    let alone = told(|message| {
        let limits = message["limits"].as_object_mut().unwrap();
        limits.remove("unified-usage-scopes");
    });
    for facts in [another_end, alone] {
        let its = "seven_day_overage_included Some(0.03)".to_owned();
        assert!(windows(&facts).contains(&its));
    }
}

#[test]
fn a_refusal_says_which_limit_refuses() {
    let refused = plugin(|message| {
        message["status"] = json!(429);
        let limits = &mut message["limits"];
        limits["unified-status"] = json!("rejected");
        limits["unified-5h-status"] = json!("rejected");
        limits["unified-5h-utilization"] = json!("1.0");
    });
    let (facts, _) = readings().plugin(&refused, RECEIVED);
    let facts = limits(&facts);
    assert_eq!(by_window(&facts, "five_hour").refusing, Some(true));
    assert_eq!(by_window(&facts, "seven_day").refusing, Some(false));

    // Used up, and paid for beyond the plan: requests still go through.
    let paying = plugin(|message| {
        let limits = &mut message["limits"];
        limits["unified-overage-status"] = json!("allowed");
        limits["unified-5h-status"] = json!("rejected");
        limits["unified-5h-utilization"] = json!("1.0");
    });
    let (facts, _) = readings().plugin(&paying, RECEIVED);
    for limit in limits(&facts) {
        assert_eq!(limit.refusing, Some(false), "{:?}", limit.window);
        assert_eq!(limit.at_end, [AtEnd::Budget, AtEnd::Blocked]);
    }

    // Nothing but the refusal: no number is made up for it.
    let bare = plugin(|message| {
        message["status"] = json!(429);
        message["limits"] =
            json!({"unified-5h-status": "rejected", "unified-7d-status": "allowed"});
    });
    let (facts, pass) = readings().plugin(&bare, RECEIVED);
    let [limit] = limits(&facts)[..] else {
        panic!()
    };
    assert_eq!(
        (limit.amount.used_fraction(), limit.refusing),
        (None, Some(true))
    );
    assert_eq!(pass.drift.len(), 2);
}

#[test]
fn what_is_new_is_kept_or_named_and_costs_nothing_else() {
    let new = plugin(|message| {
        let limits = &mut message["limits"];
        limits["unified-30d-utilization"] = json!("0.5");
        limits["unified-7d_saga-utilization"] = json!("0.6");
        limits["unified-mood"] = json!("bright");
        limits["unified-overage-utilization"] = json!("0.99");
        limits["unified-grace-5h-utilization"] = json!("0.99");
        limits["unified-5h-utilization"] = json!("lots");
        limits["unified-usage-scopes"] = json!("{broken");
        // An API key's, for each minute.
        limits["requests-remaining"] = json!("3999");
    });
    let (facts, pass) = readings().plugin(&new, RECEIVED);
    let windows: Vec<_> = limits(&facts)
        .iter()
        .map(|l| l.window.to_string())
        .collect();
    assert_eq!(windows, ["30d", "seven_day", "seven_day_saga"]);
    let names = [
        "limits.5h-utilization",
        "limits.mood",
        "limits.usage-scopes",
    ];
    assert_eq!(pass.drift.iter().collect::<Vec<_>>(), names);
    assert_eq!(pass.skipped, 0);

    // What was said of no window is kept once, beside the first.
    let facts = limits(&facts);
    let said = |nth: usize, name| facts[nth].extras.get(&crate::provider(), name);
    for (name, value) in [
        ("overage_utilization", "0.99"),
        ("grace_5h_utilization", "0.99"),
        ("mood", "bright"),
    ] {
        assert_eq!(said(0, name), Some(&json!(value)), "{name}");
        assert_eq!(said(1, name), None, "{name}");
    }
}

/// A limit that is used up stays where it is while what is paid for goes up.
#[test]
fn what_is_paid_beyond_the_plan_is_followed() {
    let readings = readings();
    let paid: Vec<_> = ["0.10", "0.10", "0.25"]
        .iter()
        .zip(0..)
        .flat_map(|(share, minute)| {
            let at = TAKEN + minute * 60_000;
            let message = plugin(|message| {
                message["at"] = json!(at);
                let limits = &mut message["limits"];
                limits["unified-overage-status"] = json!("allowed");
                limits["unified-overage-utilization"] = json!(share);
                limits["unified-5h-utilization"] = json!("1.0");
            });
            let facts = readings.plugin(&message, UtcMs(at)).0;
            let facts = limits(&facts).into_iter();
            let shares = facts.filter_map(|limit| {
                let share = limit.extras.get(&crate::provider(), "overage_utilization");
                share.cloned().map(|share| (limit.at.0 - TAKEN, share))
            });
            shares.collect::<Vec<_>>()
        })
        .collect();
    // With the last time it was as it had been, as of any limit.
    let expected = [(0, "0.10"), (60_000, "0.10"), (120_000, "0.25")];
    assert_eq!(paid, expected.map(|(at, share)| (at, json!(share))));
}

#[test]
fn a_reading_is_never_from_the_future() {
    let ahead = plugin(|message| message["at"] = json!(TAKEN + 3 * DAY_MS));
    let (facts, _) = readings().plugin(&ahead, RECEIVED);
    assert!(facts.iter().all(|fact| fact.at() == RECEIVED));
    // One that waited in the inbox keeps its time.
    let later = UtcMs(TAKEN + DAY_MS);
    let (facts, _) = readings().plugin(PLUGIN.as_bytes(), later);
    assert!(facts.iter().all(|fact| fact.at() == UtcMs(TAKEN)));
}

/// Of the same login or of another, its next answer says it.
#[test]
fn a_session_that_was_not_heard_is_linked_again() {
    let source = readings();
    assert_eq!(
        links(&source.plugin(PLUGIN.as_bytes(), RECEIVED).0).len(),
        1
    );
    let (unheard, _) = source.read(Origin::Usage, USAGE.as_bytes(), RECEIVED);
    assert_eq!(limits(&unheard).len(), 2, "also right after an answer");
    assert!(limits(&unheard).iter().all(|reading| reading.unheard));
    let drawn = statusline(|input| input["cost"]["total_api_duration_ms"] = json!(1_000));
    assert_eq!(source.statusline(&drawn, RECEIVED).0.len(), 2);
    let again = plugin(|message| message["at"] = json!(TAKEN + 60_000));
    let (facts, _) = source.plugin(&again, UtcMs(TAKEN + 60_000));
    assert_eq!(links(&facts).len(), 1);
}

#[test]
fn a_session_that_changes_account_is_linked_again_and_only_then() {
    let source = readings();
    let mut seen = Vec::new();
    for (minute, account) in ["acme", "acme", "globex", "globex", "acme"]
        .iter()
        .enumerate()
    {
        let at = TAKEN + i64::try_from(minute).unwrap() * 60_000;
        let message = plugin(|message| {
            message["at"] = json!(at);
            message["account"] = json!(account);
        });
        let (facts, _) = source.plugin(&message, UtcMs(at));
        for limit in limits(&facts) {
            let expected = AccountId::in_realm("anthropic", account);
            assert_eq!(limit.account, Some(expected));
        }
        seen.extend(
            links(&facts)
                .iter()
                .map(|link| (minute, link.account.as_ref().unwrap().to_string())),
        );
    }
    let expected = [(0, "acme"), (2, "globex"), (4, "acme")];
    let expected = expected.map(|(minute, account)| (minute, format!("anthropic/{account}")));
    assert_eq!(seen, expected);
}

#[test]
fn a_statusline_tells_the_account_windows_of_its_session() {
    let received = UtcMs(1_797_636_600_000);
    let (facts, pass) = readings().statusline(STATUSLINE.as_bytes(), received);
    assert_eq!(pass, Pass::default());
    let limits = limits(&facts);
    assert_eq!((facts.len(), limits.len()), (2, 2));
    let hours = by_window(&limits, "five_hour");
    assert_eq!(hours.amount.used_fraction(), Some(0.41));
    assert_eq!(hours.resets, Some(UtcMs(1_797_640_200_000)));
    assert_eq!(hours.account, None);
    assert!(hours.session.is_some());
    // An hour before the prompt cache ends is when the answer came.
    assert_eq!(hours.at, UtcMs((1_797_640_134 - 3_600) * 1000));
}

/// Where an organization keeps the answers from plugins.
#[test]
fn what_every_plugin_may_know_is_of_no_account() {
    let (facts, pass) = readings().read(Origin::Usage, USAGE.as_bytes(), RECEIVED);
    assert_eq!(pass, Pass::default());
    let told = limits(&facts);
    assert_eq!((facts.len(), told.len()), (2, 2));
    let (of_plugin, _) = readings().plugin(PLUGIN.as_bytes(), RECEIVED);
    for limit in told {
        assert_eq!(limit.source.as_str(), PLUGIN_USAGE);
        assert_eq!((&limit.account, limit.refusing), (&None, None));
        // As fine and as old as what the plugin hears itself.
        let heard = by_window(&limits(&of_plugin), limit.window.as_str());
        assert_eq!(
            (limit.at, limit.resets, &limit.session, &limit.scope),
            (heard.at, heard.resets, &heard.session, &heard.scope)
        );
        assert_eq!(limit.amount, heard.amount);
        assert_eq!((limit.step, limit.low_by), (heard.step, heard.low_by));
    }
}

/// Claude Code says when the prompt cache ends, not when it answered. One that has no
/// prompt cache may have been answered yesterday.
#[test]
fn a_session_first_met_with_no_prompt_cache_has_no_date() {
    let undated = |input: &[u8], source: &Readings| -> Vec<_> {
        let (facts, _) = source.statusline(input, RECEIVED);
        limits(&facts).iter().map(|it| it.undated).collect()
    };
    let source = readings();
    assert_eq!(undated(STATUSLINE.as_bytes(), &source), [false, false]);
    let without = |waited: u64| {
        statusline(|input| {
            input["session_id"] = json!("another");
            input["cost"]["total_api_duration_ms"] = json!(waited);
            input.as_object_mut().unwrap().remove("prompt_cache");
        })
    };
    assert_eq!(undated(&without(982), &source), [true, true]);
    assert_eq!(undated(&without(1_500), &source), [false, false]);
}

/// It was answered while the clock was ahead, and is drawn again now that it is right.
#[test]
fn a_prompt_cache_that_was_used_later_than_now_gives_no_date() {
    let undated = |ahead: i64| {
        let used = RECEIVED.0 / 1000 + ahead;
        let drawn = statusline(|input| {
            input["prompt_cache"] = json!({"ttl": "1h", "expires_at": used + 3600});
        });
        let (facts, _) = readings().statusline(&drawn, RECEIVED);
        let limits = limits(&facts).into_iter().map(|it| (it.at, it.undated));
        limits.collect::<Vec<_>>()
    };
    assert_eq!(undated(5 * 3600), [(RECEIVED, true); 2]);
    // Two clocks never agree to the second.
    assert_eq!(undated(60), [(RECEIVED, false); 2]);
}

/// An idle session drawn for an hour must not say the account is where it was.
#[test]
fn drawing_again_is_no_new_reading() {
    let source = readings();
    let start = 1_797_636_600_000;
    let at_minute = |minute: i64| UtcMs(start + minute * 60_000);
    let drawn = |waited: u64, percent: u64| {
        statusline(|input| {
            input["cost"]["total_api_duration_ms"] = json!(waited);
            input["rate_limits"]["five_hour"]["used_percentage"] = json!(percent);
        })
    };
    let (first, _) = source.statusline(&drawn(982, 41), at_minute(0));
    assert_eq!(first.len(), 2);
    for minute in 1..60 {
        let again = source.statusline(&drawn(982, 41), at_minute(minute));
        assert_eq!(again.0, []);
    }
    // A subagent was answered. The prompt cache is the main conversation's and has not
    // moved, but the limits are from now.
    let (next, _) = source.statusline(&drawn(1_500, 43), at_minute(60));
    assert_eq!(limits(&next).last().unwrap().at, at_minute(60));
    let used: Vec<_> = limits(&next)
        .iter()
        .map(|l| l.amount.used_fraction())
        .collect();
    assert_eq!(used, [Some(0.43), Some(0.77)]);
}

#[test]
fn nothing_to_say_is_no_fault_and_what_cannot_be_read_is_counted() {
    let readings = readings();
    let first_draw = statusline(|input| {
        input.as_object_mut().unwrap().remove("rate_limits");
    });
    let quiet = readings.statusline(&first_draw, RECEIVED);
    assert_eq!(quiet, (vec![], Pass::default()));

    let cut = &STATUSLINE.as_bytes()[..STATUSLINE.len() - 40];
    for (from, message) in [
        (Origin::Statusline, cut),
        (Origin::Statusline, b"".as_slice()),
        (Origin::Plugin, b"[1,2]".as_slice()),
        (Origin::Plugin, br#"{"v":1}"#.as_slice()),
        (Origin::Plugin, b"\xff\xfe".as_slice()),
        (Origin::Usage, br#"{"v":1}"#.as_slice()),
        (Origin::Usage, br#"{"v":1,"usage":7}"#.as_slice()),
    ] {
        let (facts, pass) = readings.read(from, message, RECEIVED);
        assert_eq!((facts.len(), pass.skipped), (0, 1));
    }
    // Two writers of one file, the second with less to say.
    let twice = [PLUGIN.as_bytes(), br#"0.5"}}}"#].concat();
    let (facts, pass) = readings.plugin(&twice, RECEIVED);
    assert_eq!((facts.len(), pass.skipped), (5, 0));
}

/// Every field given every kind of value: some readings may go, nothing else may happen.
#[test]
fn no_value_of_any_field_is_trusted() {
    for fixture in [PLUGIN, STATUSLINE, USAGE] {
        let message: Value = serde_json::from_str(fixture).unwrap();
        let mut places = Vec::new();
        collect(&message, String::new(), &mut places);
        for place in places {
            for value in [
                json!(null),
                json!(-1),
                json!(1e300),
                json!("x"),
                json!([1]),
                json!({"a":1}),
            ] {
                let mut message = message.clone();
                *message.pointer_mut(&place).unwrap() = value;
                let message = message.to_string();
                for from in [Origin::Plugin, Origin::Statusline, Origin::Usage] {
                    let (facts, _) = readings().read(from, message.as_bytes(), RECEIVED);
                    assert!(facts.iter().all(|fact| fact.check().is_ok()), "{place}");
                }
            }
        }
    }
}

fn collect(value: &Value, at: String, places: &mut Vec<String>) {
    if let Value::Object(fields) = value {
        for (name, value) in fields {
            let at = format!("{at}/{name}");
            collect(value, at.clone(), places);
            places.push(at);
        }
    }
}

#[test]
fn the_statusline_adds_nothing_to_what_the_plugin_just_told() {
    let readings = readings();
    let drawn = |minutes: i64, waited: u64| {
        let input = statusline(|input| input["cost"]["total_api_duration_ms"] = json!(waited));
        let at = UtcMs(TAKEN + minutes * 60_000);
        readings.statusline(&input, at).0.len()
    };
    readings.plugin(PLUGIN.as_bytes(), RECEIVED);
    assert_eq!(drawn(1, 1_000), 0);
    // The plugin stopped: an account whose organization turns it off, say.
    assert_eq!(drawn(6, 2_000), 2);
}
