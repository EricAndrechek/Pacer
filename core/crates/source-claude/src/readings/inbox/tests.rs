use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::SystemTime;

use pacer_domain::{Fact, FactKey, LimitReading, LimitScope, WriterId};
use pacer_ports::testing::ManualClock;

use super::*;
use crate::readings::tests::{PLUGIN, STATUSLINE, limits};
use crate::transcript::testing::Folder;

/// The test files are written now, so now is what the clock has to say.
fn now() -> UtcMs {
    #[allow(clippy::disallowed_methods)]
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    UtcMs(i64::try_from(since.as_millis()).unwrap())
}

fn inbox(folder: &Folder, at: UtcMs) -> Inbox {
    let clock = Arc::new(ManualClock::at(at));
    let inbox = Inbox::new(folder.path().join("inbox"), WriterId::new("w1"), clock);
    inbox.make().unwrap();
    inbox
}

fn message(at: i64, percent: u32) -> String {
    let at = at.to_string();
    let used = format!("\"0.{percent:02}\"");
    PLUGIN
        .replace("1797637081785", &at)
        .replace("\"0.41\"", &used)
}

fn written_ago(folder: &Folder, file: &str, seconds: i64) {
    let at = u64::try_from(now().0 / 1000 - seconds).unwrap();
    let file = File::options().append(true).open(folder.path().join(file));
    let at = UNIX_EPOCH + Duration::from_secs(at);
    file.unwrap().set_modified(at).unwrap();
}

/// One pass whose facts are stored.
fn pass(inbox: &Inbox) -> (Vec<Fact>, Pass) {
    let mut facts = Vec::new();
    let pass = inbox.catch_up(None, &[], &mut |batch| {
        // Its files are deleted after this.
        assert!(batch.only_copy);
        facts.extend(batch.facts);
        Ok(())
    });
    (facts, pass.unwrap())
}

fn files(folder: &Folder) -> usize {
    let count = |path: PathBuf| fs::read_dir(path).map_or(0, Iterator::count);
    // `taken` itself is in the inbox.
    count(folder.path().join("inbox")) - 1 + count(folder.path().join("inbox/taken"))
}

#[test]
fn what_waits_is_read_once_in_the_order_it_was_written() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    folder.file(
        "inbox/plugin-7-11111111-claude-haiku-5-5.json",
        message(1_000_000, 41),
    );
    folder.file(
        "inbox/plugin-6-11111111-claude-haiku-5-5.json",
        message(2_000_000, 42),
    );
    folder.file("inbox/statusline-3-8.json", STATUSLINE);
    for (name, seconds) in [
        ("plugin-7-11111111-claude-haiku-5-5", 30),
        ("plugin-6-11111111-claude-haiku-5-5", 20),
        ("statusline-3-8", 100),
    ] {
        written_ago(&folder, &format!("inbox/{name}.json"), seconds);
    }
    let (facts, skipped) = pass(&inbox);
    assert_eq!(skipped, Pass::default());
    let hours: Vec<_> = limits(&facts)
        .into_iter()
        .filter(|limit| limit.window.as_str() == "five_hour" && limit.account.is_some())
        .map(|limit| (limit.at.0, limit.amount.used_fraction().unwrap()))
        .collect();
    assert_eq!(hours, [(1_000_000, 0.41), (2_000_000, 0.42)]);
    assert_eq!(files(&folder), 0);
    assert_eq!(pass(&inbox).0, []);
}

/// Its clock was two days ahead, and is right again. Nobody knows when it was told, only
/// that it was before now. Whose a session is, everything else knows better.
#[test]
fn what_a_clock_that_was_ahead_wrote_has_no_date() {
    let folder = Folder::new();
    let at = now();
    let ahead = at.0 + 2 * 86_400_000;
    let acme = message(at.0 - 125_000, 41);
    let globex = message(ahead, 99).replace("11111111-", "22222222-");
    folder.file("inbox/plugin-7-a-b.json", &acme);
    folder.file("inbox/plugin-8-a-b.json", &globex);
    written_ago(&folder, "inbox/plugin-7-a-b.json", 120);
    written_ago(&folder, "inbox/plugin-8-a-b.json", -2 * 86_400);
    let inbox = inbox(&folder, at);
    let waiting = inbox.waiting().unwrap();
    let (facts, _) = pass(&inbox);
    assert_eq!(waiting, facts);
    let dates = |percent: f64| -> Vec<_> {
        let of = limits(&facts).into_iter();
        let of = of.filter(|it| it.amount.used_fraction() == Some(percent));
        of.map(|it| (it.at, it.undated)).collect()
    };
    assert_eq!(dates(0.99), [(at, true)]);
    assert_eq!(dates(0.41), [(UtcMs(at.0 - 125_000), false)]);
    let mut links: Vec<_> = facts
        .iter()
        .filter(|it| matches!(it, Fact::Account(_)))
        .collect();
    links.sort_by_key(|link| link.at());
    let Fact::Account(last) = links.pop().unwrap() else {
        unreachable!()
    };
    let account = last.account.as_ref().unwrap();
    assert!(account.as_str().contains("11111111-"), "{links:?}");
    assert_eq!(links.len(), 1);
}

/// All of them are read in one minute, and a limit has one reading for each. It is the last
/// that was written, also when it says less.
#[test]
fn the_last_that_a_wrong_clock_wrote_is_the_latest() {
    let folder = Folder::new();
    let at = now();
    for (slot, percent, minutes) in [(7, 41, 10), (8, 90, 20), (9, 12, 30)] {
        let ahead = 2 * 86_400 + minutes * 60;
        let name = format!("inbox/plugin-{slot}-a-b.json");
        folder.file(&name, message(at.0 + ahead * 1_000, percent));
        written_ago(&folder, &name, -ahead);
    }
    let (facts, _) = pass(&inbox(&folder, at));
    let mut levels: Vec<_> = limits(&facts)
        .iter()
        .filter(|it| it.window == limits(&facts)[0].window && it.scope == LimitScope::Account)
        .map(|it| (it.at.0 - at.0, it.amount.used_fraction()))
        .collect();
    levels.sort_by_key(|(at, _)| *at);
    assert_eq!(
        levels,
        [(-2, Some(0.41)), (-1, Some(0.90)), (0, Some(0.12))]
    );
}

#[test]
fn only_its_owner_may_look_inside() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    inbox(&folder, now());
    for path in ["inbox", "inbox/taken"] {
        let about = fs::metadata(folder.path().join(path)).unwrap();
        assert_eq!(about.permissions().mode() & 0o777, 0o700, "{path}");
    }
}

/// Until the store has them, the files are the only copy.
#[test]
fn what_could_not_be_stored_is_there_next_time() {
    let folder = Folder::new();
    folder.file("inbox/plugin-7-a-b.json", message(1_000_000, 41));
    let at = now();
    let first = inbox(&folder, at);
    let stopped = first.catch_up(None, &[], &mut |_| Err(Stop));
    assert_eq!(stopped, Err(SourceError::Stopped));
    // Claude Code goes on and uses the same name the next day.
    folder.file("inbox/plugin-7-a-b.json", message(90_000_000, 5));
    let (facts, _) = pass(&inbox(&folder, at));
    let at: Vec<_> = facts.iter().map(Fact::at).collect();
    assert!(at.contains(&UtcMs(1_000_000)) && at.contains(&UtcMs(90_000_000)));
    assert_eq!(files(&folder), 0);
}

/// The same for a daemon, which goes on with what it remembers.
#[test]
fn a_pass_that_failed_is_told_again_in_full() {
    let folder = Folder::new();
    folder.file("inbox/plugin-7-a-b.json", message(1_000_000, 41));
    let inbox = inbox(&folder, now());
    for _ in 0..2 {
        let stopped = inbox.catch_up(None, &[], &mut |_| Err(Stop));
        assert_eq!(stopped, Err(SourceError::Stopped));
    }
    assert_eq!(pass(&inbox).0.len(), 5);
    assert_eq!(files(&folder), 0);
}

/// The step looks there for what it last said. It is read at once all the same.
#[test]
fn a_statuslines_file_stays_for_a_minute_and_is_told_once() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    folder.file("inbox/statusline-3-8.json", STATUSLINE);
    assert_eq!(pass(&inbox).0.len(), 2);
    assert_eq!(pass(&inbox), (vec![], Pass::default()));
    assert_eq!(files(&folder), 1);
    // A limit moved, and the step wrote over it.
    let moved = STATUSLINE
        .replace("\"used_percentage\":41", "\"used_percentage\":42")
        .replace(
            "\"total_api_duration_ms\":982",
            "\"total_api_duration_ms\":2000",
        );
    folder.file("inbox/statusline-3-8.json", &moved);
    let facts = pass(&inbox).0;
    let used = |limit: &&LimitReading| limit.amount.used_fraction() == Some(0.42);
    assert_eq!(limits(&facts).into_iter().filter(used).count(), 1);

    inbox.clock.sleep(Duration::from_secs(61));
    assert_eq!(pass(&inbox), (vec![], Pass::default()));
    assert_eq!(files(&folder), 0);
}

/// A daemon makes a pass for each message. A limit that does not move is not stored for
/// each, and the last time it was seen comes with the next move. Until then that is for
/// whoever asks.
#[test]
fn repeats_are_held_from_one_pass_to_the_next() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    let (mut stored, mut again) = (Vec::new(), Vec::new());
    for (minute, percent) in [(0, 41), (1, 41), (2, 41), (3, 42)] {
        let file = format!("inbox/plugin-{minute}-a-b.json");
        folder.file(&file, message(1_000_000 + minute * 60_000, percent));
        let facts = pass(&inbox).0;
        let hours = |limits: Vec<&LimitReading>| {
            let hours = limits.into_iter();
            let hours = hours.filter(|limit| limit.window.as_str() == "five_hour");
            let minutes = hours.map(|limit| (limit.at.0 - 1_000_000) / 60_000);
            minutes.collect::<Vec<_>>()
        };
        stored.extend(hours(limits(&facts)));
        again.extend(hours(inbox.said_again().iter().collect()));
    }
    assert_eq!(stored, [0, 2, 3]);
    assert_eq!(again, [1, 2]);
}

/// A command makes one pass and ends: it keeps nothing to itself.
#[test]
fn the_first_pass_tells_the_last_repeat_too() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    for minute in 0..3 {
        let file = format!("inbox/plugin-{minute}-a-b.json");
        folder.file(&file, message(1_000_000 + minute * 60_000, 41));
        written_ago(&folder, &file, 180 - minute * 60);
    }
    let facts = pass(&inbox).0;
    let last = limits(&facts).into_iter().map(|limit| limit.at.0).max();
    assert_eq!(last, Some(1_120_000));
}

#[test]
fn what_waits_can_be_read_without_taking_it() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    let name = |n: i64| format!("inbox/plugin-{n}-11111111-claude-haiku-5-5.json");
    folder.file(&name(1), message(1_000_000, 41));
    // Begun by another Pacer, and the first to be written.
    folder.file("inbox/taken/plugin-0.json.1.2.3", message(900_000, 40));
    folder.file("inbox/plugin-3-half.json", "{\"v\":1,");
    // Says the same again, which is held back by one that goes on reading.
    folder.file(&name(2), message(1_060_000, 41));
    for (nth, file) in ["inbox/taken/plugin-0.json.1.2.3", &name(1), &name(2)]
        .iter()
        .enumerate()
    {
        written_ago(&folder, file, 30 - i64::try_from(nth).unwrap());
    }
    let waiting = inbox.waiting().unwrap();
    assert_eq!(files(&folder), 4);
    let hours = limits(&waiting).into_iter();
    let hours = hours.filter(|limit| limit.window.as_str() == "five_hour");
    let levels: Vec<_> = hours
        .map(|limit| (limit.at.0, limit.amount.used_fraction()))
        .collect();
    let expected = [(900_000, 0.40), (1_000_000, 0.41), (1_060_000, 0.41)];
    assert_eq!(levels, expected.map(|(at, used)| (at, Some(used))));

    assert_eq!(pass(&inbox).0, waiting);
    assert_eq!(inbox.waiting().unwrap(), []);
    drop(folder);
    assert_eq!(inbox.waiting().unwrap(), []);
}

#[test]
fn a_message_in_the_middle_of_being_written_gets_its_time() {
    let folder = Folder::new();
    let written = now();
    let inbox = inbox(&folder, written);
    let whole = message(1_000_000, 41);
    folder.file("inbox/plugin-1-a-b.json", &whole[..300]);
    // A full disk leaves this.
    folder.file("inbox/plugin-2-a-b.json", "");
    assert_eq!(pass(&inbox), (vec![], Pass::default()));
    assert_eq!(files(&folder), 2);

    // The rest arrives where the first part went: its writer has the file open.
    let begun = fs::read_dir(folder.path().join("inbox/taken")).unwrap();
    let begun = begun.map(|entry| entry.unwrap().path());
    let begun = begun.filter(|path| path.to_string_lossy().contains("plugin-1-"));
    for path in begun {
        fs::write(path, &whole).unwrap();
    }
    assert_eq!(pass(&inbox).0.len(), 5);

    // Nobody finishes the other.
    inbox.clock.sleep(Duration::from_secs(120));
    let (facts, pass) = pass(&inbox);
    assert_eq!((facts.len(), pass.skipped), (0, 1));
    assert_eq!(files(&folder), 0);
}

/// After a `sudo claude`.
#[test]
fn a_file_that_may_not_be_read_does_not_stay_for_ever() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    folder.file("inbox/plugin-7-a-b.json", message(1_000_000, 41));
    let path = folder.path().join("inbox/plugin-7-a-b.json");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    if File::open(&path).is_ok() {
        return; // Run by root, who may read everything.
    }
    assert_eq!(pass(&inbox), (vec![], Pass::default()));
    inbox.clock.sleep(Duration::from_secs(120));
    assert_eq!(pass(&inbox).1.skipped, 1);
    assert_eq!(files(&folder), 0);
}

#[test]
fn a_store_that_never_stores_does_not_fill_the_disk() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    for attempt in 0..i64::try_from(MOST_TAKEN).unwrap() {
        let name = format!("inbox/taken/plugin-7-a-b.json.{attempt}.1");
        folder.file(&name, message(1_000_000 + attempt, 41));
    }
    for later in 1..=50 {
        folder.file("inbox/plugin-7-a-b.json", message(90_000_000 + later, 42));
        inbox.take(inbox.clock.now()).unwrap();
    }
    assert_eq!(files(&folder), MOST_TAKEN + 1);
    // It works again: all of it comes in, the last one with the next pass.
    assert_ne!(pass(&inbox).0, []);
    assert_ne!(pass(&inbox).0, []);
    assert_eq!(files(&folder), 0);
}

/// What a newer plugin says waits for a newer Pacer, which takes it in with everything
/// else.
#[test]
fn a_message_of_a_newer_form_waits_for_a_pacer_that_knows_it() {
    let newer = || format!("newer-than-{}", plugin::FORM);
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    let next = message(1_000_000, 41).replace("\"v\":1", "\"v\":2");
    folder.file(
        "inbox/plugin-7-a-b.json",
        next.replace("\"limits\"", "\"bounds\""),
    );
    folder.file("inbox/plugin-8-a-b.json", message(2_000_000, 42));
    let (facts, said) = pass(&inbox);
    assert!(facts.iter().all(|fact| fact.at() == UtcMs(2_000_000)));
    assert_eq!((facts.len(), said.skipped, said.newer), (5, 0, 1));
    // It is not read again, and not forgotten.
    let waiting = list(&folder.path().join("inbox").join(newer())).unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        pass(&inbox),
        (
            vec![],
            Pass {
                newer: 1,
                ..Pass::default()
            }
        )
    );

    // To a Pacer older still, this one was the newer.
    folder.file(
        "inbox/newer-than-0/plugin-3-a-b.json.1.2.3",
        message(500_000, 12),
    );
    let updated = self::inbox(&folder, now());
    let (facts, said) = pass(&updated);
    assert!(facts.iter().all(|fact| fact.at() == UtcMs(500_000)));
    assert_eq!((facts.len(), said.newer), (5, 1));
    assert_eq!(pass(&updated).0, []);
}

#[test]
fn what_waits_for_a_newer_pacer_is_bounded_in_time_and_number() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    let wait = |name: &str, days: i64| {
        let file = format!("inbox/newer-than-{}/{name}", plugin::FORM);
        folder.file(&file, "{\"v\":2}");
        written_ago(&folder, &file, days * 86_400);
    };
    wait("plugin-1-a-b.json.1.1.1", 31);
    wait("plugin-1-a-b.json.1.1.2", 29);
    assert_eq!(pass(&inbox).1.newer, 1);
    for nth in 0..MOST_TAKEN {
        wait(&format!("plugin-2-a-b.json.1.1.{nth}"), 1);
    }
    // The oldest goes first.
    assert_eq!(pass(&inbox).1.newer, MOST_TAKEN as u64);
    let left = list(&inbox.newer_than(plugin::FORM)).unwrap();
    let day = 2 * 86_400_000;
    assert!(left.iter().all(|file| now().0 - file.written.0 < day));
}

#[test]
fn what_another_source_leaves_stays() {
    let folder = Folder::new();
    let inbox = inbox(&folder, now());
    folder.file("inbox/otherthing-1.json", "{}");
    folder.file("inbox/.statusline-1-2.json", "{");
    assert_eq!(pass(&inbox), (vec![], Pass::default()));
    assert_eq!(files(&folder), 2);
}

#[test]
fn without_an_inbox_there_is_nothing_to_read_and_none_is_made() {
    let folder = Folder::new();
    let clock = Arc::new(ManualClock::at(now()));
    let path = folder.path().join("inbox");
    let inbox = Inbox::new(path.clone(), WriterId::new("w1"), clock);
    let read = inbox.catch_up(None, &[], &mut |_| Ok(()));
    assert_eq!(read, Err(SourceError::Unavailable("no inbox")));
    assert_eq!(inbox.wake(), Wake::NotYet);
    assert!(!path.exists());
}

/// Many sessions write while several commands read, and some of those are ended in the
/// middle. Every message is stored, and the store's keys make it once.
#[test]
fn nothing_is_lost_between_many_writers_and_readers() {
    const WRITERS: i64 = 8;
    const EACH: i64 = 40;
    let folder = Folder::new();
    let made = inbox(&folder, now());
    let store = std::sync::Mutex::new(BTreeMap::<FactKey, Fact>::new());
    let writing = AtomicBool::new(true);
    let read = |ends_early: bool| {
        let inbox = inbox(&folder, now());
        let done = inbox.catch_up(None, &[], &mut |batch| {
            if ends_early {
                return Err(Stop);
            }
            let mut store = store.lock().unwrap();
            for fact in batch.facts {
                store.insert(fact.key(), fact);
            }
            Ok(())
        });
        assert!(
            matches!(done, Ok(_) | Err(SourceError::Stopped)),
            "{done:?}"
        );
    };
    std::thread::scope(|threads| {
        let writers: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let folder = &folder;
                threads.spawn(move || {
                    for n in 0..EACH {
                        // An account for each writer, five minutes apart.
                        let at = 1_000_000_000 + n * 300_000;
                        let account = format!("{writer}1111111-");
                        let message = message(at, u32::try_from(n).unwrap() + 10)
                            .replace("11111111-", &account);
                        let name = format!("inbox/plugin-{n}-{writer}1111111-m.json");
                        folder.file(&name, message);
                    }
                })
            })
            .collect();
        for reader in 0..3 {
            let (writing, read) = (&writing, &read);
            threads.spawn(move || {
                let mut round = reader;
                while writing.load(Ordering::Relaxed) {
                    read(round % 3 == 0);
                    round += 1;
                }
            });
        }
        for writer in writers {
            writer.join().unwrap();
        }
        writing.store(false, Ordering::Relaxed);
    });
    read(false);
    drop(made);
    let store = store.into_inner().unwrap();
    let hours = store
        .keys()
        .filter(|key| key.as_str().contains("/five_hour/"));
    assert_eq!(hours.count(), usize::try_from(WRITERS * EACH).unwrap());
    assert_eq!(files(&folder), 0);
}
