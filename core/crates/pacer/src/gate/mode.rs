//! `pacer mode`: whether agents see numbers in this session ([`Pacing`]), and the one place
//! that writes a session's own choice. Agents change it only when their user asks.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use super::file::{session_tag, write_beside};
use super::known::Io;
use super::pacing::{Pacing, Said, mode_file};
use super::words::stamp;
use super::{Env, Exit, GO, MISUSED};

const HELP: &str = "\
pacer mode [gate|informed|clear]: whether agents in this Claude Code session get
to see how much of a limit is used.

  gate       go or pause only, and how to wait: what is usual in a session
  informed   with the percentages, for work that is planned by them
  clear      takes this session's choice back

Without one of them it says which it is, and where that comes from. The first of
these counts: --pacing of one command, PACER_PACING, this session's choice. In a
terminal, where a person reads, it is informed if nothing says otherwise.
";

pub fn answer(words: &[OsString], env: &Env, io: &mut dyn Io) -> Exit {
    match change_and_say(words, env, io) {
        Ok(()) => GO,
        Err(why) => {
            io.err(&format!("pace: {why}\n"));
            MISUSED
        }
    }
}

fn change_and_say(words: &[OsString], env: &Env, io: &mut dyn Io) -> Result<(), String> {
    let words: Vec<_> = words.iter().map(|word| word.to_string_lossy()).collect();
    if words.iter().any(|word| word == "-h" || word == "--help") {
        io.out(HELP);
        return Ok(());
    }
    let choice = match &words[..] {
        [] => None,
        [choice] => Some(&**choice),
        _ => return Err("mode takes one word: gate, informed or clear".to_owned()),
    };
    if let Some(choice) = choice {
        let tag = session_tag(env.get("CLAUDE_CODE_SESSION_ID"));
        let file = tag.map(|tag| mode_file(env, &tag)).ok_or_else(|| {
            format!(
                "`pacer mode {choice}` sets this Claude Code session's mode, and this is not one \
                 (CLAUDE_CODE_SESSION_ID is unset). Set PACER_PACING=gate or informed instead."
            )
        })?;
        match (choice, Pacing::named(choice)) {
            // None there is as good as one that was taken away.
            ("clear", _) => drop(fs::remove_file(&file)),
            (_, Some(mode)) => write(&file, mode, &stamp(io.now()))?,
            _ => {
                return Err(format!(
                    "'{choice}' is not a pacing mode (gate, informed, or clear)"
                ));
            }
        }
    }
    let (mode, said, warnings) = Pacing::find(None, env)?;
    for warning in warnings {
        io.err(&format!("pace: {warning}.\n"));
    }
    io.out(&format!("pacing: {} ({})\n", mode.title(), said.text()));
    if said == Said::Variable && choice.is_some_and(|choice| choice != "clear") {
        io.out(
            "PACER_PACING is set, and it outranks a session's `pacer mode`: the choice is saved \
             but has no effect while it is set.\n",
        );
    }
    io.out(match mode {
        Pacing::Gate => {
            "Agents get go, pause and resume, and how to wait: no usage numbers. For numbers, \
             `pacer mode informed` (this session) or PACER_PACING=informed (a repo's \
             .claude/settings.json \"env\").\n"
        }
        Pacing::Informed => {
            "Agents get the numbers too, and the pacer skill's planning.md applies. `pacer mode \
             gate` turns them off for this session.\n"
        }
    });
    Ok(())
}

fn write(file: &PathBuf, mode: Pacing, now: &str) -> Result<(), String> {
    let word = mode.word();
    let text = format!("{{\n  \"mode\": \"{word}\",\n  \"updatedAt\": \"{now}\"\n}}\n");
    if let Some(folder) = file.parent() {
        // What goes wrong here goes wrong below too.
        let _ = fs::create_dir_all(folder);
    }
    write_beside(file, &text).map_err(|_| format!("could not write {}", file.display()))
}
