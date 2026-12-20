//! The check: that it holds after an import, and that it does not when something is wrong.

mod common;

use std::collections::BTreeMap;

use pacer_domain::{AccountId, AccountLink, Fact, RequestId, SessionId};
use pacer_import_mac::{Check, Held, Whose, Why};
use pacer_ports::testing::MemoryStore;

use common::{Mac, OPUS, answer};

fn imported() -> Mac {
    let mac = Mac::new();
    mac.take_in();
    mac
}

/// A store with the same facts, but for what `change` does to them.
fn with(mac: &Mac, change: impl Fn(Fact) -> Option<Fact>) -> Check {
    let facts = mac.facts().into_iter().filter_map(change).collect();
    let mut other = Mac::without_transcripts();
    other.store = MemoryStore::with_id(pacer_ports::Store::id(&mac.store).clone());
    other.keep(facts);
    other.check()
}

#[test]
fn what_was_paid_beyond_the_plan_is_counted_where_nothing_can_keep_it() {
    let mac = Mac::new();
    mac.change(
        "INSERT INTO ZEXTRAUSAGESAMPLE (Z_PK, ZAMOUNTCENTS, ZSAMPLEDAT, ZSOURCE, ZACCOUNTID) VALUES
           (70, 777, 794600000.25, 'oauth', 'globex'),
           -- A limit of the same moment, and of another account.
           (71, 778, 794578200.5, 'oauth', 'acme'),
           (72, 779, 794600100, NULL, 'globex');
         INSERT INTO ZACCOUNTUSAGEARCHIVE (Z_PK, ZKIND, ZSAMPLEDAT, ZACCOUNTID, ZSOURCE,
           ZAMOUNTCENTS) VALUES (70, 'extra_usage', 794600000.25, 'globex', 'oauth', 777);",
    );
    mac.take_in();
    let check = mac.check();
    assert_eq!(check.paid_alone, 3);
    // Nothing shows them yet, and the old file has them.
    assert!(check.holds(), "{check:#?}");
    let kept = mac.readings().into_iter().filter_map(|reading| {
        let extras = serde_json::to_value(&reading.extras).unwrap();
        extras["mac-store.extra_usage_cents"].as_i64()
    });
    // The other one of the file is of the earlier of two answers in a minute.
    assert_eq!(kept.collect::<Vec<_>>(), [1234]);
}

fn is(fact: &Fact, message: &str) -> bool {
    matches!(fact, Fact::Request(request) if request.id.message() == Some(message))
}

#[test]
fn everything_is_there_after_an_import() {
    let check = imported().check();
    assert!(check.holds(), "{check:#?}");
    let requests = &check.requests;
    assert_eq!((requests.there, requests.same()), (18, 14));
    // The transcript has the end of an answer that the app saw the middle of.
    assert_eq!(requests.otherwise, 1);
    let left = [(Why::MadeUp, 1), (Why::MayBeKnown, 1), (Why::Unreadable, 1)];
    assert_eq!(requests.left, BTreeMap::from(left));
    assert_eq!((requests.newer, requests.never_read), (0, 0));
    assert_eq!(
        check.readings,
        Held {
            there: 11,
            ..Held::default()
        }
    );
    assert_eq!((check.limits, check.unnamed, check.paid_alone), (9, 1, 0));
    assert_eq!(
        check.links,
        Held {
            there: 8,
            ..Held::default()
        }
    );
    assert_eq!(
        check.folders,
        Held {
            there: 2,
            ..Held::default()
        }
    );
}

#[test]
fn it_fails_when_a_request_is_missing() {
    let mac = imported();
    let check = with(&mac, |fact| (!is(&fact, "msg_03")).then_some(fact));
    assert_eq!((check.requests.missing, check.requests.wrong), (1, 0));
    assert!(!check.holds());
}

#[test]
fn it_fails_when_a_number_is_another() {
    let mac = imported();
    let check = with(&mac, |mut fact| {
        if is(&fact, "msg_03")
            && let Fact::Request(request) = &mut fact
        {
            request.tokens.cache_read = Some(1);
        }
        Some(fact)
    });
    assert_eq!((check.requests.missing, check.requests.wrong), (0, 1));
    assert!(!check.holds());
}

#[test]
fn it_fails_when_the_thinking_is_lost_and_not_when_there_is_more() {
    let mac = imported();
    let thought = |of: &'static str, tokens: Option<u64>| {
        with(&mac, move |mut fact| {
            if is(&fact, of)
                && let Fact::Request(request) = &mut fact
            {
                request.tokens.thinking = tokens;
            }
            Some(fact)
        })
    };
    let check = thought("msg_01", None);
    assert_eq!((check.requests.missing, check.requests.wrong), (0, 1));
    // The transcript says what the app did not know to ask.
    let check = thought("msg_11", Some(5));
    assert!(check.holds(), "{check:#?}");
    assert_eq!(check.requests.same(), 14);
}

#[test]
fn it_fails_when_two_mistakes_make_one_sum() {
    // Two requests with each other's numbers: no sum of the day says it.
    let mac = imported();
    let check = with(&mac, |mut fact| {
        if is(&fact, "msg_21")
            && let Fact::Request(request) = &mut fact
        {
            request.tokens.output = Some(300);
            request.tokens.input = Some(3);
        } else if is(&fact, "msg_22")
            && let Fact::Request(request) = &mut fact
        {
            request.tokens.output = Some(200);
            request.tokens.input = Some(2);
        }
        Some(fact)
    });
    assert_eq!((check.requests.wrong, check.requests.uneven), (2, 0));
    assert!(!check.holds());
}

#[test]
fn it_fails_when_a_reading_is_missing_or_wrong() {
    let mac = imported();
    let at = mac.readings()[0].at;
    let check = with(&mac, |fact| match fact {
        Fact::Limit(reading) if reading.at == at => None,
        fact => Some(fact),
    });
    // Two limits were read then.
    assert_eq!((check.readings.missing, check.readings.wrong), (2, 0));
    assert!(!check.holds());

    let check = with(&mac, |fact| match fact {
        Fact::Limit(mut reading) if reading.at == at => {
            reading.amount = pacer_domain::Amount::share(0.07);
            Some(reading.into())
        }
        fact => Some(fact),
    });
    assert_eq!((check.readings.missing, check.readings.wrong), (0, 2));
    assert!(!check.holds());
}

#[test]
fn it_fails_when_a_link_or_a_folder_is_missing() {
    let mac = imported();
    let check = with(&mac, |fact| match fact {
        Fact::Account(link) if link.session.is_some() => None,
        fact => Some(fact),
    });
    assert_eq!(check.links.missing, 2);
    assert!(!check.holds());
    let check = with(&mac, |fact| match fact {
        Fact::Folder(look) if look.folder.ends_with("/web") => None,
        fact => Some(fact),
    });
    assert_eq!(check.folders.missing, 1);
    assert!(!check.holds());
}

/// A transcript's copy with nothing but zeros stood for the row that the app had read, and the
/// row was left out as known.
#[test]
fn it_fails_when_a_row_counts_for_nothing() {
    let mac = Mac::new();
    mac.take_in();
    let zeros = r#"{"type":"assistant","timestamp":"2026-03-05T12:02:00.500Z","sessionId":"s-fork","requestId":"req_03","message":{"id":"msg_03","model":"claude-opus-4-5-20251101","stop_reason":"end_turn","usage":{"input_tokens":0,"output_tokens":0}}}"#;
    mac.transcript("s-fork", &[format!("{zeros}\n")]);
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    let check = with(&mac, |fact| {
        let is_row = matches!(&fact, Fact::Request(it) if it.source.as_str() == "mac-store");
        (!(is_row && is(&fact, "msg_03"))).then_some(fact)
    });
    assert_eq!((check.requests.missing, check.requests.less), (0, 1));
    assert!(!check.holds());
}

/// Also while its account, its plan and all sums are right: what is wrong is what the session
/// does next.
#[test]
fn it_fails_when_a_session_was_linked_that_followed_the_login() {
    let mac = imported();
    let link = |of: &'static str, account: Option<&'static str>| {
        let linked = |fact: &Fact| match fact {
            Fact::Account(link) if link.session.as_ref()?.as_str() == "s-profile" => {
                Some(link.clone())
            }
            _ => None,
        };
        let one = mac.facts().iter().find_map(linked).unwrap();
        let mut facts = mac.facts();
        facts.push(Fact::from(AccountLink {
            session: Some(SessionId::new(of)),
            account: account.map(|it| AccountId::in_realm("anthropic", it)),
            ..one
        }));
        let mut other = Mac::without_transcripts();
        other.store = MemoryStore::with_id(pacer_ports::Store::id(&mac.store).clone());
        other.keep(facts);
        other.check()
    };
    // As everybody's, at all times or at one.
    for (of, account) in [("s-gone", Some("acme")), ("s-mixed", Some("globex"))] {
        let check = link(of, account);
        assert_eq!((check.links.missing, check.links.wrong), (0, 1), "{of}");
        assert!(!check.holds());
    }
    // To nobody, as the app did not know whose it was.
    assert_eq!(link("s-gap", None).links.wrong, 1);
    // The one that is there already.
    let check = link("s-profile", Some("globex"));
    assert!(check.holds(), "{check:#?}");
}

/// The app goes on after an import, and a login can come to be a session's own one.
#[test]
fn a_link_of_an_earlier_run_is_borne_out_by_what_its_session_did_first() {
    let mac = imported();
    mac.change(
        "UPDATE ZACCOUNTACTIVATION SET ZENDEDAT = 794690000 WHERE Z_PK = 4;
         INSERT INTO ZACCOUNTACTIVATION (Z_PK, ZSTARTEDAT, ZACCOUNTID, ZSOURCE)
           VALUES (9, 794690000, 'globex', 'observed');",
    );
    mac.change(
        "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, ZACCOUNTID, \
         ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, \
         ZCACHECREATION1HTOKENS) VALUES (30, 'msg_30:req_30', 794700000, 's-profile', \
         'model-a', 'globex', 1, 2, 0, 0, 0)",
    );
    let taken = mac.take_in();
    assert_eq!(taken.links.added, 1);
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
}

#[test]
fn it_fails_before_anything_was_taken_in() {
    let check = Mac::new().check();
    assert!(!check.holds());
    // All but the two that a transcript tells, and the three that the rules leave out.
    assert_eq!(check.requests.missing, 13);
    assert_eq!(check.readings.missing, 11);
}

#[test]
fn what_only_this_store_has_is_no_mistake() {
    let mac = imported();
    // One from after the last row of the old file, and one from before it.
    mac.transcript(
        "s-new",
        &[
            answer("s-new", "2026-03-05T08:00:00.000", "90", 1, 2),
            answer("s-new", "2026-03-08T08:00:00.000", "91", 1, 2),
        ],
    );
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    assert_eq!((check.requests.newer, check.requests.never_read), (1, 1));
}

#[test]
fn whose_and_which_project_is_told() {
    let check = imported().check();
    // The last request of the session that changed its login, by what is known of it here.
    let whose = Whose {
        same: 15,
        another: 1,
        ..Whose::default()
    };
    assert_eq!(check.whose, whose);
    let app: Vec<_> = check.projects["/work/acme/app"].iter().collect();
    let [(Some(project), 10)] = app[..] else {
        panic!("{app:?}")
    };
    assert_eq!(project.as_str(), "git:git.example.com/acme/app");
    assert_eq!(check.projects.len(), 4);
}

#[test]
fn the_cost_of_a_day_is_compared_where_the_tokens_are_the_same() {
    let mac = imported();
    // Three billionths for each token is what everything costs in these tests.
    mac.change(
        "UPDATE ZDAILYAGGREGATE SET ZTOTALCOSTUSD = 3e-9 * (ZINPUTTOKENS + ZOUTPUTTOKENS \
         + ZCACHEREADTOKENS + ZCACHECREATION5MTOKENS + ZCACHECREATION1HTOKENS)",
    );
    let cost = mac.check().cost;
    // On one day the app had counted what is left out here.
    assert_eq!((cost.compared, cost.differ, cost.not_compared), (3, 0, 1));
    assert!((cost.here - cost.there).abs() < 1e-9 && cost.here > 0.0);
    mac.change("UPDATE ZDAILYAGGREGATE SET ZTOTALCOSTUSD = ZTOTALCOSTUSD + 0.0002 WHERE Z_PK = 1");
    let check = mac.check();
    assert_eq!(check.cost.differ, 1);
    assert!(check.holds());
}

/// A transcript has a time for each line of an answer, and the two took another one.
#[test]
fn another_time_of_the_same_answer_is_told_and_no_mistake() {
    let mac = Mac::without_transcripts();
    let line = |at| answer("s-here", at, "11", 14, 24);
    mac.transcript("s-here", &[line("2026-03-06T12:00:38.500")]);
    mac.take_in();
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    assert_eq!((check.requests.moved, check.requests.otherwise), (1, 0));

    // What was taken in from the file is as it is there, to the millisecond.
    let check = with(&mac, |mut fact| {
        if is(&fact, "msg_03")
            && let Fact::Request(request) = &mut fact
        {
            request.at.0 += 1;
        }
        Some(fact)
    });
    assert_eq!(check.requests.wrong, 1);
    assert!(!check.holds());
}

#[test]
fn a_request_at_midnight_is_found_on_either_side() {
    let mac = Mac::without_transcripts();
    // The transcript's copy that counts is of the next day.
    mac.change(
        "UPDATE ZTOKENSAMPLE SET ZSAMPLEDAT = 794534399.999, ZOUTPUTTOKENS = 4 WHERE Z_PK = 9",
    );
    mac.transcript(
        "s-here",
        &[answer("s-here", "2026-03-07T00:00:00.001", "10", 13, 500)],
    );
    mac.take_in();
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    assert_eq!(check.requests.otherwise, 1);
    let id = RequestId::new("req_10", Some("msg_10".to_owned()));
    assert!(mac.requests().iter().all(|request| request.id != id));
    assert!(
        mac.requests()
            .iter()
            .any(|it| it.model.as_ref().unwrap().as_str() == OPUS)
    );
}
