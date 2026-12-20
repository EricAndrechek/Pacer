//! `pacer feedback`: what is wrong with Pacer, told to Pacer. Agents used to write a way
//! around it into their memory, which outlived the mistake.
//!
//! Always a line in a file of this computer. The text also goes to Pacer's makers, where
//! that is not turned off (`core/docs/reports.md`). The command is a success either way.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::Path;

use serde_json::{Value, json};

use super::file::StateFile;
use super::known::Io;
use super::words::stamp;
use super::{Env, Exit, GO, MISUSED, pace_folder};
use crate::open::VERSION;

/// Where what was said goes from here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(feature = "online"),
    allow(dead_code, reason = "such a build passes nothing on")
)]
pub enum Passed {
    /// The background service sends it within a minute.
    ToTheDaemon,
    /// Pacer.app does, which this program is a part of.
    ToTheApp,
    /// It was turned off, or this build has no address to send to.
    ToNobody,
    /// Too much was said today already.
    NotToday,
}

/// Passes a text on, with what the last gate said.
pub type PassOn<'a> = &'a dyn Fn(&str, Option<&str>) -> Passed;

/// Takes out of a text who somebody is and what opens a door, whose home is the second.
/// Nothing in a build that has no code for it.
pub type Clean<'a> = &'a dyn Fn(&str, &str) -> Option<String>;

const ISSUES: &str = "https://github.com/EricAndrechek/Pacer/issues/new";
/// Of the text in a link to GitHub, which takes no longer ones.
const LONGEST_ISSUE: usize = 4_000;
const LONGEST_TITLE: usize = 60;
/// In the place of what was said, in a build without the code that cleans it.
const SAY_IT_HERE: &str = "(Please say here what is wrong, without names, paths and keys. This \
                           Pacer cannot take them out, so it left out what you said.)";

const USAGE: &str = "\
usage: pacer feedback [--local] [--] \"TEXT\"

  Says what is wrong with Pacer, such as a wrong verdict or a missing option.
  It is kept in ~/.claude/pace/feedback.jsonl. The text alone is also sent to
  Pacer's makers, without the names of people, home folders and keys, unless
  crash reports are off (`pacer telemetry`, or the settings of Pacer.app).

  --local     keeps it on this computer (PACER_FEEDBACK=local does too)
  -h, --help  prints this
  --          ends the options, for a text that starts with a dash:
              pacer feedback -- \"--cap 85 paused me\"
";

/// What was typed.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Say { text: String, local: bool },
    Unknown(String),
}

/// Only the first words can be options: all after them is the text, which often quotes a
/// command with options of its own. A wrong one is refused, or `feedback --hlep` would be
/// something that somebody said.
fn read(words: &[OsString]) -> Asked {
    let words: Vec<_> = words.iter().map(|word| word.to_string_lossy()).collect();
    let mut local = false;
    let mut rest = &words[..];
    while let [word, after @ ..] = rest
        && word.starts_with('-')
        && word != "-"
    {
        rest = after;
        match &**word {
            "--" => break,
            "-h" | "--help" => return Asked::Help,
            "--local" => local = true,
            unknown => return Asked::Unknown(unknown.to_owned()),
        }
    }
    let text = rest.join(" ").trim().to_owned();
    Asked::Say { text, local }
}

pub fn answer(
    words: &[OsString],
    env: &Env,
    io: &mut dyn Io,
    file: &StateFile,
    pass_on: PassOn<'_>,
    clean: Clean<'_>,
) -> Exit {
    let (text, local) = match read(words) {
        Asked::Help => {
            io.out(USAGE);
            return GO;
        }
        Asked::Unknown(word) => {
            io.err(&format!(
                "pace: feedback does not take {word}. Text that starts with a dash goes after --.\n"
            ));
            io.err(USAGE);
            return MISUSED;
        }
        Asked::Say { text, .. } if text.is_empty() => {
            io.err(
                "pace: feedback needs the text: pacer feedback \"what you ran, what it printed\"\n",
            );
            return MISUSED;
        }
        Asked::Say { text, local } => (text, local),
    };
    let last = file.read().map(|contents| contents.latest());
    let status = last.as_ref().map(|last| last.text("status"));
    let is_local = local || env.get("PACER_FEEDBACK") == Some("local");
    let passed = match is_local {
        true => Passed::ToNobody,
        false => pass_on(&text, status),
    };

    let mut line = json!({
        "ts": stamp(io.now()),
        "text": text,
        "version": VERSION,
        "cwd": std::env::current_dir().unwrap_or_default().to_string_lossy(),
        "stateFile": file.path.to_string_lossy(),
    });
    if let Some(id) = env.get("CLAUDE_CODE_SESSION_ID") {
        line["sessionId"] = json!(id);
    }
    if let Ok(whole) = fs::read(&file.path) {
        let whole = String::from_utf8_lossy(&whole);
        let as_json = serde_json::from_str(&whole);
        line["lastVerdict"] = as_json.unwrap_or_else(|_| Value::from(&*whole));
    }
    if passed == Passed::ToTheApp {
        // The app reads the file, and passes on what has this and nothing else.
        line["send"] = json!(true);
    }
    let inbox = pace_folder(env).join("feedback.jsonl");
    let shown = inbox.display();
    if add(&inbox, &line).is_err() {
        io.err(&format!("pace: could not write {shown}\n"));
        return MISUSED;
    }
    let saved = format!("pace: feedback saved to {shown}");
    let keep = "Add --local to keep it on this machine.";
    match passed {
        Passed::ToTheDaemon => io.out(&format!(
            "{saved}, and Pacer's background service sends the text to its makers. {keep}\n"
        )),
        Passed::ToTheApp => io.out(&format!(
            "{saved}, and Pacer.app sends the text to its makers, unless its crash reports are \
             off. {keep}\n"
        )),
        Passed::ToNobody | Passed::NotToday => {
            let why = match passed {
                Passed::NotToday => "enough was sent today, so nothing left this machine",
                _ => "nothing was sent anywhere",
            };
            let home = env.get("HOME").unwrap_or("/");
            let link = issue(&text, last.as_ref(), &|text| clean(text, home));
            io.out(&format!(
                "{saved} — {why}.\nTo file it as an issue, open:\n{link}\n"
            ));
        }
    }
    GO
}

/// In one go, so that what two sessions say at once is two whole lines.
fn add(file: &Path, line: &Value) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut how = File::options();
    how.append(true).create(true);
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    how.open(file)?.write_all(format!("{line}\n").as_bytes())
}

/// A link that opens GitHub with an issue filled in. Everybody can read one once it is
/// filed, so it has nothing about this machine or session in it, and what was said goes
/// through what cleans it for Pacer's makers too. What cannot be cleaned is left out.
fn issue(
    text: &str,
    last: Option<&super::file::Entry>,
    clean: &dyn Fn(&str) -> Option<String>,
) -> String {
    let text = clean(text);
    let said = text.as_deref().unwrap_or(SAY_IT_HERE);
    let mut body = format!("{said}\n\n---\npacer {VERSION}");
    if let Some(last) = last {
        // It can name a login.
        let note = clean(last.text("note")).filter(|note| !note.is_empty());
        let note = note.map_or_else(String::new, |note| format!(" — {note}"));
        let model = match last.text("model") {
            "" => "every",
            model => model,
        };
        let _ = write!(
            body,
            "\nLast verdict: {}{note} (model {model}, cap {}, margin {})",
            last.text("status"),
            last.cap(),
            last.bare("margin").unwrap_or("0"),
        );
    }
    body += "\nReported with `pacer feedback`.";
    let body: String = body.chars().take(LONGEST_ISSUE).collect();
    let mut title = "pacer feedback".to_owned();
    if let Some(text) = text {
        title += ": ";
        title.extend(text.chars().take(LONGEST_TITLE));
        if text.chars().count() > LONGEST_TITLE {
            title.pop();
            title.push('…');
        }
    }
    format!("{ISSUES}?title={}&body={}", encoded(&title), encoded(&body))
}

/// For a part of an address: only what always stands for itself stays.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(line: &[&str]) -> Asked {
        let words: Vec<_> = line.iter().map(OsString::from).collect();
        read(&words)
    }

    fn say(text: &str, local: bool) -> Asked {
        let text = text.to_owned();
        Asked::Say { text, local }
    }

    #[test]
    fn only_the_first_words_are_options() {
        assert_eq!(
            asked(&["gate --cap 85 said GO"]),
            say("gate --cap 85 said GO", false)
        );
        assert_eq!(asked(&["gate", "--cap", "85"]), say("gate --cap 85", false));
        assert_eq!(asked(&["--local", "--", "--cap 85"]), say("--cap 85", true));
        assert_eq!(asked(&["-", "is", "fine"]), say("- is fine", false));
        assert_eq!(asked(&["text", "--help"]), say("text --help", false));
        assert_eq!(asked(&["--local", "--help"]), Asked::Help);
        assert_eq!(asked(&["-h"]), Asked::Help);
        assert_eq!(asked(&["--lcoal", "x"]), Asked::Unknown("--lcoal".into()));
        assert_eq!(asked(&["--local"]), say("", true));
        assert_eq!(asked(&[" "]), say("", false));
    }

    #[test]
    fn a_link_opens_an_issue_with_nothing_of_the_machine_in_it() {
        let clean = |text: &str| Some(text.replace("acme", "~"));
        let link = issue("a+b & c#d: 97% — \n", None, &clean);
        assert!(link.starts_with(ISSUES), "{link}");
        assert!(
            link.contains("a%2Bb%20%26%20c%23d%3A%2097%25%20%E2%80%94"),
            "{link}"
        );
        let long = issue(&"x".repeat(9_000), None, &clean);
        assert!(long.len() < 2 * LONGEST_ISSUE, "{}", long.len());

        // And without what nobody could clean.
        let link = issue("in acme", None, &clean);
        assert!(
            link.contains("?title=pacer%20feedback%3A%20in%20~&body=in%20~%0A"),
            "{link}"
        );
        let link = issue("in acme", None, &|_| None);
        assert!(
            link.contains("?title=pacer%20feedback&body=%28Please%20say"),
            "{link}"
        );
        assert!(!link.contains("acme"), "{link}");
    }

    #[test]
    fn the_help_fits_a_terminal() {
        for line in USAGE.lines() {
            assert!(line.chars().count() <= 80, "{line}");
        }
    }
}
