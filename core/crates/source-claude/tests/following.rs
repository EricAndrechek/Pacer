//! Reading a transcript as it is written, and noticing when it is not the one that
//! was read before.

mod common;

use std::fs;

use common::{Machine, answer, sum};
use pacer_domain::Fact;
use pacer_ports::{Batch, Pass, SourceError, UsageSource, Wake, Why};

#[test]
fn only_new_lines_are_read() {
    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 1, true));
    machine.catch_up(None);
    let (_, batches) = machine.catch_up(None);
    assert!(batches.is_empty(), "nothing changed, so nothing is stored");

    machine.append("acme/s1.jsonl", answer("r2", "10:00:01.000", 2, true));
    let (_, batches) = machine.catch_up(Some(&["acme/s1.jsonl"]));
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].facts.len(), 1);
    assert_eq!(machine.ids(), ["r1", "r2"]);
}

#[test]
fn only_what_changed_is_looked_at() {
    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 1, true));
    machine.write("globex/s2.jsonl", answer("r2", "10:00:00.000", 1, true));
    machine.catch_up(Some(&["acme"]));
    assert_eq!(machine.ids(), ["r1"]);
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1", "r2"]);
}

#[test]
fn a_line_still_being_written_is_left_until_it_is_whole() {
    let machine = Machine::new();
    let (first, second) = (
        answer("r1", "10:00:00.000", 1, true),
        answer("r2", "10:00:01.000", 2, true),
    );
    let (start, rest) = second.split_at(100);
    machine.write("acme/s1.jsonl", first + start);
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1"]);
    assert_eq!(machine.missed(), [(Why::Unfinished, false, 1)]);

    // Whole but for its line end, so it may still be growing.
    machine.append("acme/s1.jsonl", rest.trim_end());
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1"]);
    machine.append("acme/s1.jsonl", "\n");
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1", "r2"]);
    assert_eq!(machine.missed(), []);
}

#[test]
fn a_line_that_a_crash_cut_off_takes_the_next_one_with_it() {
    let machine = Machine::new();
    let [one, two, three] = ["r1", "r2", "r3"].map(|id| answer(id, "10:00:00.000", 1, true));
    machine.write("acme/s1.jsonl", &one[..100]);
    machine.catch_up(None);
    assert_eq!(machine.missed(), [(Why::Unfinished, false, 1)]);
    machine.append("acme/s1.jsonl", two + &three);
    machine.catch_up(None);
    assert_eq!(machine.missed(), [(Why::Broken, false, 1)]);
    assert_eq!(machine.ids(), ["r3"]);
}

#[test]
fn a_shorter_file_is_read_from_its_start() {
    let machine = Machine::new();
    let line = |id: &str| answer(id, "10:00:00.000", 1, true);
    machine.write("acme/s1.jsonl", line("r1") + &line("r2"));
    machine.catch_up(None);
    machine.write("acme/s1.jsonl", line("r3"));
    machine.catch_up(None);
    // What the old one held was still used.
    assert_eq!(machine.ids(), ["r1", "r2", "r3"]);
    machine.append("acme/s1.jsonl", line("r4"));
    machine.catch_up(None);
    assert_eq!(machine.ids(), ["r1", "r2", "r3", "r4"]);
}

#[test]
fn another_file_in_its_place_is_read_from_its_start() {
    let line = |id: &str| answer(id, "10:00:00.000", 1, true);
    // As long as the first, and longer.
    for new in [line("r2"), line("r2") + &line("r3")] {
        let machine = Machine::new();
        machine.write("acme/s1.jsonl", line("r1"));
        machine.catch_up(None);
        // Another time of change even on a disk that only counts seconds.
        fs::remove_file(machine.at("acme/s1.jsonl")).unwrap();
        machine.write("acme/s1.jsonl", &new);
        let file = fs::File::options()
            .write(true)
            .open(machine.at("acme/s1.jsonl"));
        let later = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_900_000_000);
        file.unwrap().set_modified(later).unwrap();
        machine.catch_up(None);
        assert_eq!(machine.ids().len(), 1 + new.lines().count());
    }
}

/// A reader that counted too much, and whose mistake is corrected: the transcript is
/// read again, once, and what it says replaces what is stored.
#[test]
fn a_newer_reader_reads_again_and_replaces_what_an_older_one_made() {
    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 5, true));
    let mut read = Vec::new();
    let mut take = |batch: Batch| {
        read.push(batch);
        Ok(())
    };
    machine.source.catch_up(None, &[], &mut take).unwrap();
    let [mut old] = read.try_into().unwrap();
    for fact in &mut old.facts {
        if let Fact::Request(request) = fact {
            request.reader -= 1;
            request.tokens.output = Some(5000);
        }
    }
    for checkpoint in &mut old.checkpoints {
        let state = checkpoint.state.take().unwrap();
        let mut state: serde_json::Value = serde_json::from_slice(&state).unwrap();
        state["reader"] = (state["reader"].as_u64().unwrap() - 1).into();
        checkpoint.state = Some(state.to_string().into_bytes());
    }
    machine.keep(old);
    let output = || machine.requests()[0].tokens.output;
    assert_eq!(output(), Some(5000));

    machine.catch_up(None);
    assert_eq!((machine.ids().len(), output()), (1, Some(5)));
    let (_, batches) = machine.catch_up(None);
    assert!(batches.is_empty(), "it is read again once");
}

/// An answer says what it misses whoever read it, so it is told to the store, once.
#[test]
fn what_is_missing_is_kept_after_its_transcript_is_gone() {
    let machine = Machine::new();
    let line = answer("r1", "10:00:00.000", 5, true);
    let new = line.replace(r#""usage":{"#, r#""usage":{"audio_input_tokens":777,"#);
    machine.write("acme/s1.jsonl", format!("{new}{{\n"));
    machine.write("acme/s2.jsonl", "{\n");
    machine.catch_up(None);
    let audio = || Why::Uncounted("usage.audio_input_tokens".to_owned());
    let all = [(Why::Broken, false, 2), (audio(), false, 1)];
    assert_eq!(machine.missed(), all);
    let (_, batches) = machine.catch_up(None);
    assert!(batches.is_empty());

    // What comes after it is no news about it.
    machine.append("acme/s1.jsonl", line.replace("r1", "r2"));
    let (_, batches) = machine.catch_up(None);
    assert_eq!((batches[0].facts.len(), batches[0].gaps.len()), (1, 0));
    machine.append("acme/s1.jsonl", new.replace("r1", "r3"));
    machine.catch_up(None);
    assert_eq!(
        machine.missed(),
        [(Why::Broken, false, 2), (audio(), false, 2)]
    );

    // Claude Code deletes a transcript after a month. What was used is still missing.
    fs::remove_file(machine.at("acme/s1.jsonl")).unwrap();
    machine.catch_up(None);
    assert_eq!(
        machine.missed(),
        [(Why::Broken, false, 1), (audio(), true, 2)]
    );
    // One that takes its place begins anew.
    machine.write("acme/s1.jsonl", line);
    machine.catch_up(None);
    assert_eq!(machine.missed(), [(Why::Broken, false, 1)]);
}

#[cfg(unix)]
#[test]
fn a_project_that_is_kept_elsewhere_is_read_once() {
    use std::os::unix::fs::symlink;

    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 1, true));
    let projects = machine.at("acme").parent().unwrap().to_owned();
    let home = projects.ancestors().nth(2).unwrap().to_owned();
    let elsewhere = home.join(".drive/globex");
    fs::create_dir_all(elsewhere.join("s2/subagents")).unwrap();
    fs::write(
        elsewhere.join("s2/subagents/a.jsonl"),
        answer("r2", "10:00:00.000", 1, true),
    )
    .unwrap();
    let link = |to: &std::path::Path, name: &str| symlink(to, projects.join(name)).unwrap();
    link(&elsewhere, "globex");
    link(&elsewhere, "globex-too");
    link(&elsewhere.join("s2"), "part-of-globex");
    link(&projects, "round");
    link(&projects.join("acme"), "acme-too");
    link(&home, "home");
    link(&home.join("gone"), "gone");

    let (pass, _) = machine.catch_up(None);
    assert_eq!(
        (machine.ids(), pass.unread),
        (vec!["r1".into(), "r2".into()], 0)
    );
    assert_eq!(machine.checkpoints(), 2);
    // It is known for the work of a subagent.
    let kind = machine.requests()[1].extras.clone();
    assert!(format!("{kind:?}").contains("subagent"));
    let (_, batches) = machine.catch_up(None);
    assert!(batches.is_empty());

    // What is new there is noticed and read, and so is a link that is new.
    let watched = Wake::Changes(vec![projects.clone(), elsewhere.clone()]);
    assert_eq!(machine.source.wake(), watched);
    let new = elsewhere.join("s3.jsonl");
    fs::write(&new, answer("r3", "10:00:00.000", 1, true)).unwrap();
    machine.catch_up(Some(&[new.to_str().unwrap()]));
    assert_eq!(machine.ids(), ["r1", "r2", "r3"]);
    let other = home.join(".drive/initech");
    fs::create_dir_all(&other).unwrap();
    let line = answer("r4", "10:00:00.000", 1, true);
    fs::write(other.join("s4.jsonl"), line).unwrap();
    link(&other, "initech");
    machine.catch_up(Some(&["initech"]));
    assert_eq!(machine.ids(), ["r1", "r2", "r3", "r4"]);
}

#[cfg(unix)]
#[test]
fn what_cannot_be_opened_is_counted_and_read_once_it_can() {
    use std::os::unix::fs::PermissionsExt;

    let machine = Machine::new();
    for (file, id) in [("acme/s1", "r1"), ("acme/s2", "r2"), ("globex/s3", "r3")] {
        let line = answer(id, "10:00:00.000", 1, true);
        machine.write(&format!("{file}.jsonl"), line);
    }
    let set = |path: &str, mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(machine.at(path), mode).unwrap();
    };
    set("acme/s1.jsonl", 0);
    set("globex", 0);
    if fs::read_dir(machine.at("globex")).is_ok() {
        return; // root may read anything
    }
    for _ in 0..2 {
        assert_eq!(machine.catch_up(None).0.unread, 2);
        assert_eq!(machine.ids(), ["r2"]);
    }
    set("acme/s1.jsonl", 0o600);
    set("globex", 0o700);
    assert_eq!(machine.catch_up(None).0.unread, 0);
    assert_eq!(machine.ids(), ["r1", "r2", "r3"]);
}

#[test]
fn a_deleted_file_is_forgotten_and_its_facts_are_not() {
    let machine = Machine::new();
    machine.write("acme/s1.jsonl", answer("r1", "10:00:00.000", 1, true));
    machine.write("acme/s2.jsonl", answer("r2", "10:00:00.000", 1, true));
    machine.write("acme/s3.jsonl", answer("r3", "10:00:00.000", 1, true));
    machine.catch_up(None);
    assert_eq!(machine.checkpoints(), 3);
    fs::remove_file(machine.at("acme/s1.jsonl")).unwrap();
    machine.catch_up(Some(&["acme/s1.jsonl"]));
    assert_eq!(machine.checkpoints(), 2);
    fs::remove_file(machine.at("acme/s2.jsonl")).unwrap();
    machine.catch_up(None);
    assert_eq!(machine.checkpoints(), 1);
    assert_eq!(machine.ids(), ["r1", "r2", "r3"]);
}

#[test]
fn without_a_folder_there_is_nothing_to_read_yet() {
    let machine = Machine::new();
    let (pass, _) = machine.catch_up_until(None, usize::MAX);
    let Err(error) = pass else {
        panic!("there is nothing to read")
    };
    assert!(matches!(error, SourceError::Unavailable(_)));
    assert!(!error.to_string().contains('/'), "a path is somebody's");
    assert_eq!(machine.source.wake(), Wake::NotYet);

    machine.write("acme/s1.jsonl", "");
    let (pass, batches) = machine.catch_up(None);
    assert_eq!((pass, batches[0].facts.len()), (Pass::default(), 0));
    let projects = machine.at("acme").parent().unwrap().to_owned();
    assert_eq!(machine.source.wake(), Wake::Changes(vec![projects]));
}

#[test]
fn a_read_that_is_stopped_goes_on_where_it_was() {
    let machine = Machine::new();
    let lines = |from: u32, to: u32| -> String {
        let line = |n: u32| answer(&format!("r{n:05}"), "10:00:00.000", 1, true);
        (from..to).map(line).collect()
    };
    machine.write("acme/s1.jsonl", lines(0, 3000));
    let (pass, _) = machine.catch_up_until(None, 1);
    assert!(matches!(pass, Err(SourceError::Stopped)));
    let stored = machine.ids().len();
    assert!((1..3000).contains(&stored), "{stored}");

    let (_, batches) = machine.catch_up(None);
    let read: usize = batches.iter().map(|batch| batch.facts.len()).sum();
    assert_eq!(read, 3000 - stored, "nothing is read twice");
    assert_eq!(machine.ids().len(), 3000);

    // And with several readers at once.
    let machine = Machine::with_readers();
    for file in 0..10 {
        let from = 3000 + file * 500;
        machine.write(&format!("acme/more-{file}.jsonl"), lines(from, from + 500));
    }
    let (pass, _) = machine.catch_up_until(None, 1);
    assert!(matches!(pass, Err(SourceError::Stopped)));
    machine.catch_up(None);
    assert_eq!(machine.ids().len(), 5000);
}

/// For whoever waits for a long history: each file counts once, when its end was reached.
#[test]
fn batches_say_how_many_files_are_read() {
    let machine = Machine::new();
    let portions = |batches: &[Batch]| -> Vec<(usize, usize)> {
        let portions = batches.iter().filter_map(|batch| batch.portion);
        portions
            .map(|portion| (portion.files, portion.of))
            .collect()
    };
    let line = |n: u32| answer(&format!("r{n:05}"), "10:00:00.000", 1, true);
    machine.write("acme/long.jsonl", (0..3000).map(line).collect::<String>());
    let (_, batches) = machine.catch_up(None);
    assert_eq!(portions(&batches), [(0, 1), (1, 1)]);

    // And with several readers at once.
    let machine = Machine::with_readers();
    for file in 0..20 {
        machine.write(&format!("acme/s{file}.jsonl"), line(5000 + file));
    }
    let (_, batches) = machine.catch_up(None);
    let portions = portions(&batches);
    assert_eq!(portions.iter().map(|(files, _)| files).sum::<usize>(), 20);
    assert!(portions.iter().all(|(_, of)| *of == 20), "{portions:?}");
}

/// Each batch is stored on its own, and that writes the same dozen pages whatever is in it. So
/// what agents write between two looks is one batch, in however many transcripts.
#[test]
fn a_few_lines_in_many_transcripts_are_one_batch() {
    let machine = Machine::new();
    for round in 0..2 {
        for file in 0..30 {
            let id = format!("r{:03}", round * 100 + file);
            let name = format!("acme/s1/subagents/agent-{file}.jsonl");
            machine.append(&name, answer(&id, "10:00:00.000", 1, true));
        }
        let (_, batches) = machine.catch_up(None);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].facts.len(), 30);
        assert_eq!(batches[0].checkpoints.len(), 30);
    }
    assert_eq!(machine.ids().len(), 60);
}

/// The same files read all at once by several readers, one at a time in another
/// order, and in pieces that end anywhere.
#[test]
fn the_facts_are_the_same_however_they_are_read() {
    let files: Vec<(String, String)> = (0..30)
        .map(|file: u32| {
            let name = match file % 3 {
                0 => format!("acme/s{file}.jsonl"),
                1 => format!("acme/s1/subagents/agent-{file}.jsonl"),
                _ => format!("acme/s1/subagents/workflows/w{file}/agent-{file}.jsonl"),
            };
            let lines = (0..20).map(|line: u32| {
                // Each request is in several files, finished in some of them.
                let request = format!("r{}", (file * 7 + line * 5) % 90);
                let time = format!("10:{file:02}:{line:02}.000");
                let finished = (file + line).is_multiple_of(4);
                let output = u64::from(line % 5 + 1) * if finished { 100 } else { 1 };
                match line {
                    7 => format!(
                        "{{\"type\":\"ai-title\",\"aiTitle\":\"T{file}\",\"sessionId\":\"s1\"}}\n"
                    ),
                    9 => format!(
                        "{{\"type\":\"user\",\"promptId\":\"p{file}\",\"cwd\":\"/work/é\"}}\n"
                    ),
                    11 => "{\"type\":\"assistant\",\n".to_owned(),
                    _ => answer(&request, &time, output, finished),
                }
            });
            (name, lines.collect())
        })
        .collect();

    let at_once = Machine::with_readers();
    for (name, text) in &files {
        at_once.write(name, text);
    }
    at_once.catch_up(None);
    let broken = [(Why::Broken, false, 30)];
    assert_eq!(at_once.missed(), broken);

    let one_by_one = Machine::new();
    for (name, text) in files.iter().rev() {
        one_by_one.write(name, text);
        one_by_one.catch_up(Some(&[name]));
    }

    let in_pieces = Machine::new();
    for piece in 0..5 {
        for (index, (name, text)) in files.iter().enumerate() {
            let size = text.len().div_ceil(5) + index;
            let pieces: Vec<_> = text.as_bytes().chunks(size).collect();
            in_pieces.append(name, pieces.get(piece).copied().unwrap_or_default());
        }
        in_pieces.catch_up(None);
    }

    let expected = at_once.facts();
    assert!(sum(&at_once.requests())[1] > 0);
    for other in [one_by_one, in_pieces] {
        assert_eq!(other.missed(), broken);
        for (found, expected) in other.facts().iter().zip(&expected) {
            assert_eq!(found, expected);
        }
        assert_eq!(other.facts().len(), expected.len());
    }
}
