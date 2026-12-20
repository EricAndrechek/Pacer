//! What is made of each kind of row, as `core/docs/import-mac.md` says.

mod common;

use std::collections::BTreeSet;

use pacer_domain::{AccountLink, Evidence, Fact, FolderObservation, SessionId, UtcMs};
use pacer_import_mac::{Took, Why};
use pacer_source_claude::API_WINDOWS;

use common::{DAY, MINUTE, Mac, NOON, OPUS, minutes_after_noon};

fn links(mac: &Mac) -> Vec<AccountLink> {
    let links = mac.facts().into_iter().filter_map(|fact| match fact {
        Fact::Account(link) => Some(link),
        _ => None,
    });
    let mut links: Vec<_> = links.collect();
    links.sort_by_key(|link| (link.session.clone(), link.at));
    links
}

#[test]
fn a_request_says_what_its_row_did() {
    let mac = Mac::new();
    mac.take_in();
    let requests = mac.requests();
    let first = &requests[0];
    assert_eq!(first.id.request(), Some("req_01"));
    assert_eq!(first.id.message(), Some("msg_01"));
    assert_eq!(first.at, UtcMs(NOON - 2 * DAY));
    assert_eq!((first.reader, first.finished), (1, false));
    assert_eq!(first.writer.as_str(), "this-mac");
    assert_eq!(first.session.as_ref().unwrap().as_str(), "s-gone");
    assert_eq!(first.model.as_ref().unwrap().as_str(), OPUS);
    // The folder it ran in, not the project the app counted it for.
    assert_eq!(first.folder.as_deref(), Some("/work/acme/app/web"));
    assert_eq!(first.client.as_deref(), Some("2.1.60"));
    assert_eq!(first.speed.as_deref(), Some("standard"));
    assert_eq!(first.region.as_deref(), Some("us"));
    let tokens = &first.tokens;
    assert_eq!((tokens.input, tokens.output), (Some(100), Some(2000)));
    assert_eq!(tokens.cache_read, Some(30_000));
    assert_eq!(
        (tokens.cache_write_5m, tokens.cache_write_1h),
        (Some(4000), Some(500))
    );
    assert_eq!(tokens.thinking, Some(700));
    let cost = first.cost.as_ref().unwrap();
    assert!((cost.amount - 0.25).abs() < 1e-12);

    // What the app did not know stays unknown, and what it wrote as zero stays zero.
    let other = requests.iter().find(|it| it.id.index().is_some()).unwrap();
    assert_eq!(
        (other.tokens.cache_read, other.tokens.thinking),
        (Some(0), None)
    );
    assert_eq!(
        (&other.speed, &other.region, other.cost.is_none()),
        (&None, &None, true)
    );
    // Whose it was is nowhere in it.
    let text = serde_json::to_string(&requests).unwrap();
    assert!(!text.contains("account") && !text.contains("globex\""));
}

#[test]
fn rows_are_left_out_for_one_reason_each() {
    let mac = Mac::new();
    let taken = mac.take_in();
    assert_eq!(
        taken.requests,
        Took {
            rows: 18,
            added: 13,
            there: 0
        }
    );
    // A transcript tells of one the same, and of the other more.
    assert_eq!(taken.known, 2);
    let left: Vec<_> = taken.left.into_iter().collect();
    assert_eq!(
        left,
        [(Why::MadeUp, 1), (Why::MayBeKnown, 1), (Why::Unreadable, 1)]
    );
}

#[test]
fn a_row_without_a_key_is_known_by_what_it_says() {
    let mac = Mac::new();
    // The app stored it twice, as it stored every copy of an answer it had no id of.
    mac.change("INSERT INTO ZTOKENSAMPLE SELECT 99, 24, 1, ZCACHECREATION1HTOKENS, ZCACHECREATION5MTOKENS, ZCACHEREADTOKENS, ZINPUTTOKENS, ZOUTPUTTOKENS, ZSAMPLEDAT, ZSOURCECOSTUSD, ZCCVERSION, ZDATE, ZDEDUPKEY, ZMODEL, ZPROJECTPATH, ZSESSIONID, ZORIGINALPROJECTPATH, ZLOCALHOUR, ZACCOUNTID, ZINFERENCEGEO, ZSPEED, ZTHINKINGTOKENS FROM ZTOKENSAMPLE WHERE Z_PK = 6");
    mac.take_in();
    let named: Vec<_> = mac
        .requests()
        .iter()
        .filter_map(|it| it.id.stand_in().map(str::to_owned))
        .collect();
    let stand_in = |at: i64, counts: &str| format!("s-gone {at} {OPUS} {counts} 0 0 0");
    assert_eq!(
        named,
        [
            stand_in(NOON - DAY + 250, "10 20"),
            stand_in(NOON - DAY + 10_000, "11 21")
        ]
    );
    let check = mac.check();
    assert!(check.holds(), "{check:?}");
    assert_eq!(check.requests.left[&Why::Twice], 1);
}

#[test]
fn one_answer_of_the_server_is_one_reading_of_each_limit() {
    let mac = Mac::new();
    let taken = mac.take_in();
    let readings = mac.readings();
    let source = |source: &str| {
        readings
            .iter()
            .filter(|it| it.source.as_str() == source)
            .count()
    };
    assert_eq!(taken.readings.rows, 18);
    assert_eq!((source("usage-endpoint"), source("claude-swap")), (8, 3));

    let (session, week) = (API_WINDOWS[0].window, API_WINDOWS[1].window);
    let of = |account: Option<&str>, window: &str| {
        let all = readings.iter().filter(move |it| {
            it.account.as_ref().map(pacer_domain::AccountId::as_str) == account
                && it.window.as_str() == window
                && it.source.as_str() == "usage-endpoint"
        });
        all.collect::<Vec<_>>()
    };
    let [first] = of(Some("anthropic/globex"), session)[..] else {
        panic!("{readings:?}")
    };
    // The later of two in a minute. The earlier one had more to say, and is not it.
    assert_eq!(first.at, UtcMs(NOON + 10 * MINUTE + 30_500));
    assert_eq!(first.amount.used_fraction(), Some(0.4));
    assert_eq!(first.resets, Some(UtcMs(NOON + 150 * MINUTE + 457)));
    let [full, _] = of(Some("anthropic/acme"), session)[..] else {
        panic!("{readings:?}")
    };
    let extras = serde_json::to_value(&full.extras).unwrap();
    assert_eq!(extras["mac-store.reader"], 1);
    assert_eq!(extras["mac-store.extra_usage_cents"], 1234);
    assert_eq!(full.severity.as_deref(), Some("critical"));
    assert_eq!(of(Some("anthropic/acme"), week).len(), 1);
    // Whose they were the app did not know.
    assert_eq!(of(None, session).len(), 2);
}

#[test]
fn the_login_is_followed_from_one_account_to_the_next() {
    let mac = Mac::new();
    mac.take_in();
    let all = links(&mac);
    let (login, _) = all.split_at(all.iter().take_while(|it| it.session.is_none()).count());
    let said: Vec<_> = login
        .iter()
        .map(|link| {
            let account = link.account.as_ref().map_or("-", |it| it.as_str());
            let plan = link.plan.as_ref();
            (link.at, account, link.evidence.as_str(), plan.cloned())
        })
        .collect();
    let max = |of: &str| Some(of.to_owned());
    let plans: BTreeSet<_> = said.iter().filter_map(|it| it.3.clone()).collect();
    assert_eq!(plans.len(), 2, "{plans:?}");
    let [x20, x5] = [&said[1].3, &said[5].3];
    assert_eq!(
        said,
        [
            (UtcMs(0), "anthropic/acme", "imported", None),
            // Its plan was first seen here.
            (
                UtcMs(NOON - DAY),
                "anthropic/acme",
                "imported",
                max(x20.as_deref().unwrap())
            ),
            (UtcMs(NOON), "anthropic/globex", "login_file", None),
            (minutes_after_noon(120), "-", "login_file", None),
            (
                minutes_after_noon(180),
                "anthropic/acme",
                "login_file",
                max(x20.as_deref().unwrap())
            ),
            (
                minutes_after_noon(240),
                "anthropic/acme",
                "login_file",
                max(x5.as_deref().unwrap())
            ),
        ]
    );
    assert_eq!(login[0].name.as_deref(), Some("Acme Corp"));
    // Not what somebody called it, and never an address.
    assert_eq!(login[2].name, None);
    let text = serde_json::to_string(&mac.facts()).unwrap();
    for private in ["the big one", "the other one", "alex"] {
        assert!(!text.contains(private), "{private}");
    }
    let extras = serde_json::to_value(&login[0].extras).unwrap();
    assert_eq!(extras["mac-store.source"], "backfill");
    assert_eq!(extras["mac-store.reader"], 1);
}

#[test]
fn a_session_on_another_login_has_a_link_of_its_own() {
    let mac = Mac::new();
    mac.take_in();
    let sessions: Vec<_> = links(&mac)
        .into_iter()
        .filter(|it| it.session.is_some())
        .collect();
    // Not the one that changed its login on the way.
    let [agent, profile] = &sessions[..] else {
        panic!("{sessions:?}")
    };
    assert_eq!(profile.session.as_ref().unwrap().as_str(), "s-profile");
    assert_eq!(
        profile.account.as_ref().unwrap().as_str(),
        "anthropic/globex"
    );
    assert_eq!(profile.at, minutes_after_noon(300));
    assert_eq!(profile.evidence.as_str(), "imported");

    // An agent of Claude Desktop's is on a login of its own, also where that is the same
    // account as everybody's.
    assert_eq!(agent.session.as_ref().unwrap().as_str(), "s-agent");
    assert_eq!(agent.account.as_ref().unwrap().as_str(), "anthropic/acme");
    assert_eq!(agent.evidence, Evidence::SessionRecord);
}

/// What the sessions of `rows` are linked to: a session, a minute after noon, and whose the app
/// said that the request was. Globex was logged in from noon for two hours, then nobody for
/// one, and then Acme.
fn linked(rows: &[(&str, i64, &str)]) -> Vec<(String, String)> {
    let mac = Mac::without_transcripts();
    mac.change("DELETE FROM ZTOKENSAMPLE");
    for (row, (session, minute, whose)) in (1..).zip(rows) {
        let at = 794_577_600 + minute * 60;
        mac.change(&format!(
            "INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, \
             ZACCOUNTID, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, \
             ZCACHECREATION1HTOKENS) VALUES ({row}, 'msg_{row}:req_{row}', {at}, '{session}', \
             'model-a', {whose}, 1, 2, 0, 0, 0)"
        ));
    }
    mac.take_in();
    let links = links(&mac).into_iter().filter_map(|link| {
        let account = link
            .account
            .map_or("nobody".to_owned(), |it| it.to_string());
        Some((link.session?.to_string(), account))
    });
    links.collect()
}

/// A link is for good, and one for a session counts for all that it ever does.
#[test]
fn a_session_gets_a_link_only_when_every_request_says_so_and_one_for_sure() {
    let (acme, globex) = ("'acme'", "'globex'");
    let of_globex = [("s1".to_owned(), "anthropic/globex".to_owned())];
    // Long after Acme signed in.
    assert_eq!(
        linked(&[("s1", 241, globex), ("s1", 245, globex)]),
        of_globex
    );
    // One that began soon after it, and went on.
    assert_eq!(
        linked(&[("s1", 181, globex), ("s1", 241, globex)]),
        of_globex
    );
    // One request was as everybody's, so the session follows the login like everybody.
    assert_eq!(linked(&[("s1", 100, globex), ("s1", 245, globex)]), []);
    assert_eq!(linked(&[("s1", 200, acme), ("s1", 245, globex)]), []);
    // Soon after the login has changed, a session can still be on the one before.
    assert_eq!(linked(&[("s1", 181, globex), ("s1", 238, globex)]), []);
    assert_eq!(linked(&[("s1", 125, globex), ("s1", 190, globex)]), []);
    // Two accounts, and neither is the login's.
    assert_eq!(linked(&[("s1", 70, acme), ("s1", 245, globex)]), []);
}

/// That the app did not know whose a request was says nothing of who was logged in.
#[test]
fn nobody_is_linked_to_nobody_but_an_agent() {
    for nobody in ["NULL", "''", "'default'"] {
        assert_eq!(linked(&[("s1", 245, nobody), ("s1", 250, nobody)]), []);
        let mac = Mac::new();
        mac.change(&format!(
            "UPDATE ZTOKENSAMPLE SET ZACCOUNTID = {nobody} \
             WHERE ZSESSIONID IN ('s-agent', 's-profile')"
        ));
        mac.take_in();
        let sessions: Vec<_> = links(&mac)
            .into_iter()
            .filter_map(|it| Some((it.session?, it.account)))
            .collect();
        // Its login is one of its own, so it was not everybody's.
        assert_eq!(sessions, [(SessionId::new("s-agent"), None)], "{nobody}");
    }
}

/// The app had two ways to know of another login. Where no profile had this one, it was the
/// record that Claude Desktop keeps, and the session does not follow the ordinary login.
#[test]
fn a_session_on_a_login_that_no_profile_had_was_claude_desktops() {
    let evidence = |sql: &str| {
        let mac = Mac::new();
        mac.change(sql);
        mac.take_in();
        let of_session = |it: &AccountLink| {
            let session = it.session.as_ref().map(SessionId::as_str);
            session == Some("s-profile")
        };
        links(&mac).into_iter().find(of_session).unwrap().evidence
    };
    assert_eq!(
        evidence("DELETE FROM ZACCOUNTACTIVATION WHERE ZROOTPATH IS NOT NULL"),
        Evidence::SessionRecord
    );
    // A file that cannot say who had a profile does not say that nobody had.
    assert_eq!(
        evidence("ALTER TABLE ZACCOUNTACTIVATION DROP COLUMN ZROOTPATH"),
        Evidence::from("imported".to_owned())
    );
}

#[test]
fn only_folders_that_git_spoke_of_are_taken_in() {
    let mac = Mac::new();
    let taken = mac.take_in();
    assert_eq!((taken.folders.added, taken.folders_left), (2, 3));
    let looks = mac.facts().into_iter().filter_map(|fact| match fact {
        Fact::Folder(look) => Some(look),
        _ => None,
    });
    let mut looks: Vec<FolderObservation> = looks.collect();
    looks.sort_by(|a, b| a.folder.cmp(&b.folder));
    let said = looks.iter().map(|look| {
        let repository = look.repository.as_ref().unwrap();
        let address = repository.remotes[0].address.as_str();
        (
            look.folder.as_str(),
            repository.top.as_str(),
            repository.subpath.as_str(),
            address,
        )
    });
    // One project, and no password in its name.
    let address = "git.example.com/acme/app";
    assert_eq!(
        said.collect::<Vec<_>>(),
        [
            ("/work/acme/app", "/work/acme/app", "", address),
            ("/work/acme/app/web", "/work/acme/app", "web", address),
        ]
    );
}
