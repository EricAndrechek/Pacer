//! Running it: again, after being killed, on older files, and on what is none.

// A helper that fails is a failed test.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use pacer_domain::{Evidence, Fact, SourceId, Tokens};
use pacer_import_mac::{Error, OldStore, Transcripts, Why};
use pacer_ports::{Grain, Store, UsageQuery, Views, WriterRole};

use common::Mac;

/// What every page is worked out from.
fn totals(mac: &Mac) -> Vec<pacer_ports::UsageRow> {
    let query = UsageQuery {
        grain: Grain::Day,
        by: vec![
            pacer_ports::Dim::Model,
            pacer_ports::Dim::Account,
            pacer_ports::Dim::Project,
        ],
        ..UsageQuery::default()
    };
    mac.store.usage(&query).unwrap().value
}

fn places(mac: &Mac) -> usize {
    let ledger = mac.store.writer(WriterRole::Command).unwrap();
    ledger
        .checkpoints(&SourceId::new("mac-store"), None)
        .unwrap()
        .len()
}

#[test]
fn a_second_run_changes_nothing() {
    let mac = Mac::new();
    mac.take_in();
    let (facts, sums) = (mac.facts(), totals(&mac));
    assert_eq!(places(&mac), 0);
    let again = mac.take_in();
    assert!(!again.went_on);
    for took in [again.requests, again.readings, again.links, again.folders] {
        assert_eq!(took.added, 0);
    }
    assert_eq!((mac.facts(), totals(&mac)), (facts, sums));
}

/// Kills a run after each batch that there is, in a store that `sql` changed before.
fn killed_after_each_batch(sql: &str) -> usize {
    let made = || {
        let mac = Mac::new();
        mac.change(sql);
        mac
    };
    let whole = made();
    whole.take_in_by(2, usize::MAX).unwrap();
    let mut killed = 0;
    for batches in 1.. {
        let mac = made();
        if mac.take_in_by(2, batches).is_ok() {
            break;
        }
        killed += 1;
        assert_eq!(places(&mac), 1);
        mac.store
            .is_full
            .store(false, std::sync::atomic::Ordering::Relaxed);
        // Killed between the last fact and the word that it was the last, all is there.
        assert_eq!(mac.check().holds(), mac.facts() == whole.facts());
        let rest = mac.take_in();
        assert!(rest.went_on);
        assert_eq!(places(&mac), 0);
        assert_eq!(mac.facts(), whole.facts(), "killed after {batches}");
        assert_eq!(totals(&mac), totals(&whole));
        assert!(mac.check().holds());
    }
    killed
}

#[test]
fn a_run_that_was_killed_goes_on_wherever_that_was() {
    // Thirteen requests and eleven readings by two, and the few before them.
    let killed = killed_after_each_batch("");
    assert!(killed > 10, "{killed}");
}

/// The place is kept to the millisecond, and some of the app's times are finer.
#[test]
fn a_run_that_was_killed_before_a_time_between_two_milliseconds_misses_none() {
    killed_after_each_batch(
        "UPDATE ZRATELIMITSAMPLE SET ZSAMPLEDAT = ZSAMPLEDAT - 0.0003;
         UPDATE ZUSAGELIMITSAMPLE SET ZSAMPLEDAT = ZSAMPLEDAT - 0.0003;
         UPDATE ZEXTRAUSAGESAMPLE SET ZSAMPLEDAT = ZSAMPLEDAT - 0.0003;
         UPDATE ZACCOUNTUSAGEARCHIVE SET ZSAMPLEDAT = ZSAMPLEDAT - 0.0003;",
    );
}

/// A row that is stored cannot be taken back, and its transcript would tell it once more.
#[test]
fn rows_without_a_key_wait_until_every_transcript_could_be_read() {
    let (mac, whole) = (Mac::new(), Mac::new());
    whole.take_in();
    mac.read.set(Transcripts::Some);
    for added in [11, 0] {
        let taken = mac.take_in();
        assert_eq!((taken.requests.added, taken.left[&Why::Unread]), (added, 2));
        // The session of the third one is here: that its transcript has it is known.
        assert_eq!(taken.left[&Why::MayBeKnown], 1);
        let check = mac.check();
        assert!(!check.holds() && check.is_sound(), "{check:#?}");
        assert_eq!(check.requests.left[&Why::Unread], 2);
    }
    mac.read.set(Transcripts::All);
    assert_eq!(mac.take_in().requests.added, 2);
    assert!(mac.check().holds());
    whole.set_up();
    assert_eq!((mac.facts(), totals(&mac)), (whole.facts(), totals(&whole)));

    // What is here already is no news, whatever can be read.
    mac.read.set(Transcripts::Some);
    let taken = mac.take_in();
    assert_eq!((taken.requests.added, taken.links.added), (0, 0));
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
}

/// The next run goes on where it was and still comes to what was left for later.
#[test]
fn a_run_that_was_killed_comes_back_to_the_rows_that_it_left_for_later() {
    let whole = Mac::new();
    whole.take_in();
    for batches in 1.. {
        let mac = Mac::new();
        mac.read.set(Transcripts::Some);
        if mac.take_in_by(2, batches).is_ok() {
            assert!(batches > 10, "{batches}");
            break;
        }
        mac.store
            .is_full
            .store(false, std::sync::atomic::Ordering::Relaxed);
        mac.read.set(Transcripts::All);
        assert!(mac.take_in().went_on);
        assert_eq!(mac.facts(), whole.facts(), "killed after {batches}");
    }
}

#[test]
fn work_that_came_since_is_taken_in_by_the_next_run() {
    let mac = Mac::new();
    mac.take_in();
    mac.change("INSERT INTO ZTOKENSAMPLE (Z_PK, ZDEDUPKEY, ZSAMPLEDAT, ZSESSIONID, ZMODEL, ZINPUTTOKENS, ZOUTPUTTOKENS, ZCACHEREADTOKENS, ZCACHECREATION5MTOKENS, ZCACHECREATION1HTOKENS) VALUES (40, 'msg_40:req_40', 794600000, 's-gone', 'model-a', 1, 2, 3, 4, 5)");
    assert!(!mac.check().holds());
    assert_eq!(mac.take_in().requests.added, 1);
    assert!(mac.check().holds());
}

#[test]
fn the_old_file_is_not_touched() {
    let mac = Mac::new();
    let beside = || {
        let folder = mac.file().parent().unwrap().to_owned();
        let files = fs::read_dir(folder)
            .unwrap()
            .map(|it| it.unwrap().file_name());
        let mut files: Vec<_> = files.collect();
        files.sort();
        files
    };
    let (bytes, files) = (fs::read(mac.file()).unwrap(), beside());
    mac.take_in();
    mac.check();
    assert!(fs::read(mac.file()).unwrap() == bytes);
    // Nor has it a new one beside it, which the app would find.
    assert_eq!(beside(), files);
}

#[test]
fn what_is_still_in_its_log_is_read_too() {
    let mac = Mac::new();
    // Kept open, so that SQLite does not clear the log up.
    let app = rusqlite::Connection::open(mac.file()).unwrap();
    app.execute_batch("UPDATE ZTOKENSAMPLE SET ZOUTPUTTOKENS = 71 WHERE Z_PK = 4")
        .unwrap();
    mac.take_in();
    let third = mac
        .requests()
        .into_iter()
        .find(|it| it.id.message() == Some("msg_03"));
    assert_eq!(third.unwrap().tokens.output, Some(71));
    assert!(mac.check().holds());
}

#[test]
fn an_older_file_says_less_and_is_still_taken_in() {
    let mac = Mac::new();
    mac.change(
        "ALTER TABLE ZTOKENSAMPLE DROP COLUMN ZTHINKINGTOKENS;
         ALTER TABLE ZTOKENSAMPLE DROP COLUMN ZACCOUNTID;
         ALTER TABLE ZTOKENSAMPLE DROP COLUMN ZORIGINALPROJECTPATH;
         ALTER TABLE ZRATELIMITSAMPLE DROP COLUMN ZACCOUNTID;
         DROP TABLE ZUSAGELIMITSAMPLE; DROP TABLE ZACCOUNTUSAGEARCHIVE;
         DROP TABLE ZEXTRAUSAGESAMPLE; DROP TABLE ZACCOUNT; DROP TABLE ZACCOUNTACTIVATION;
         DROP TABLE ZZ002ACCOUNTPLANEVENT; DROP TABLE ZPROJECTPATHPROBE;
         DROP TABLE ZDAILYAGGREGATE;",
    );
    let lacks = mac.old().lacks();
    assert!(
        lacks.contains(&"TokenSample.thinkingtokens".to_owned()),
        "{lacks:?}"
    );
    assert!(lacks.contains(&"AccountActivation".to_owned()), "{lacks:?}");
    let taken = mac.take_in();
    assert_eq!((taken.requests.added, taken.links.added), (13, 1));
    // Nobody is named, and an agent of Claude Desktop's was still not on the ordinary login.
    let link = mac.facts().into_iter().find_map(|fact| match fact {
        Fact::Account(link) => Some(link),
        _ => None,
    });
    let link = link.unwrap();
    assert_eq!(link.session.as_ref().unwrap().as_str(), "s-agent");
    assert_eq!(
        (link.account, link.evidence),
        (None, Evidence::SessionRecord)
    );
    let requests = mac.requests();
    assert!(
        requests
            .iter()
            .all(|it| it.tokens.thinking.is_none() && it.folder.is_none())
    );
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    assert_eq!(check.cost.compared, 0);
}

#[test]
fn a_file_without_the_numbers_is_refused_before_anything_is_stored() {
    let mac = Mac::new();
    mac.change("ALTER TABLE ZTOKENSAMPLE DROP COLUMN ZCACHECREATION1HTOKENS");
    let error = OldStore::open(&mac.file(), Path::new("/")).err();
    assert_eq!(error, Some(Error::Lacks("ZCACHECREATION1HTOKENS")));
}

#[test]
fn another_file_is_told_apart_from_an_old_store() {
    let mac = Mac::new();
    let open = |name: &str, bytes: &[u8]| {
        let path = mac.file().with_file_name(name);
        fs::write(&path, bytes).unwrap();
        OldStore::open(&path, Path::new("/")).err()
    };
    assert_eq!(
        open("notes.txt", b"not a database, and longer than a header"),
        Some(Error::NotTheApps)
    );
    assert_eq!(open("empty", b""), Some(Error::NotTheApps));
    let missing = OldStore::open(&mac.file().with_file_name("none.sqlite"), Path::new("/")).err();
    assert!(matches!(missing, Some(Error::Old { .. })));
    // It is not made either.
    assert!(!mac.file().with_file_name("none.sqlite").exists());
}

#[test]
fn a_broken_row_costs_no_other() {
    let mac = Mac::new();
    mac.change(
        "UPDATE ZTOKENSAMPLE SET ZSAMPLEDAT = NULL WHERE Z_PK = 1;
         UPDATE ZTOKENSAMPLE SET ZINPUTTOKENS = 'many' WHERE Z_PK = 2;
         UPDATE ZTOKENSAMPLE SET ZCCVERSION = x'ff00' WHERE Z_PK = 3;
         UPDATE ZRATELIMITSAMPLE SET ZSAMPLEDAT = NULL WHERE Z_PK = 1;
         UPDATE ZACCOUNTACTIVATION SET ZSTARTEDAT = NULL WHERE Z_PK = 3;
         UPDATE ZPROJECTPATHPROBE SET ZPROBEDAT = 'then' WHERE Z_PK = 1;",
    );
    let taken = mac.take_in();
    assert_eq!(taken.requests.added, 11);
    let third = mac
        .requests()
        .into_iter()
        .find(|it| it.id.message() == Some("msg_02"));
    assert_eq!(third.unwrap().client, None);
    let check = mac.check();
    assert!(check.holds(), "{check:#?}");
    let none = Tokens::default();
    assert!(mac.requests().iter().all(|request| request.tokens != none));
}
