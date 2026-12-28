//! `pacer config`: every setting of `core/docs/settings.md` by its name, for whoever has no
//! window to set it in, and for scripts.

pub mod port;

use std::ffi::OsString;
use std::fmt::Write;
use std::io::{self, Write as _};
use std::sync::Arc;

use lexopt::prelude::{Long, Short, Value as Word, ValueExt};
use pacer_api::{OneSetting, SETTING, Setting, Settings, setting_path, to_json};
use pacer_daemon::decoded;
use pacer_domain::settings::SettingName;
use pacer_platform_native::SystemClock;
use serde_json::{Map, Value};

use crate::args::misused;
use crate::open::{Pacer, locations};
use crate::projects::{known, one_called, with_projects};
use crate::usage::plain;
use crate::{Failure, reports, settings_file};
use port::Token;

const HELP: &str = "\
pacer config [--json]: everything that is set, and what holds where nothing is.

  get NAME             what holds, as JSON
  set NAME VALUE       sets it
  set NAME FIELD=VALUE ...
                       sets only these fields; `FIELD=` takes one out
  unset NAME           takes back what was set
  path                 where the settings file is, which has all that is set
  token                whether there is a token for the API's port
  token make           makes one
  token set            sets the one that comes in, as from `< FILE`
  token remove         has none any more

VALUE is JSON, or on or off. These are all the names:

  project.color/PROJECT        hex=#2f80ed
  project.budget/PROJECT       day_usd=20 week_usd=80
  collection/ID                name=Acme, and projects, inside, except
  collection.folders/ID        folders=[\"/work/acme\"]
  alert.limit/AGENT/LIMIT      at=[75,90], on=false
  alert.rule/ID                name=Busy metric=day_cost above=100
  alert.day_cost, alert.reset, alert.early_reset, alert.day_summary, alert.login
  alerts.on, online.limits, online.prices, online.keychain, update.automatic
  api.port                     on port=7223 address=127.0.0.1
  desktop.folders              folders=[\"/work/Claude-Acme\"], for a Claude
                               Desktop with a folder of its own
  spare.folders                folders=[\"~/work/acme\"], whose work waits until
                               another login has spare capacity
  menubar                      icon=rings, what the menu bar shows
  telemetry.crashes, telemetry.usage, as `pacer telemetry` turns them

What is set is in the settings file too, which you can keep with your dotfiles:
what you change there is taken in. A line that is missing changes nothing, and
is written again: `pacer config unset NAME` takes a setting back.

With `api.port` on, other programs can ask Pacer at that address. Without a
token, whoever can reach it can read what you used, when, in which projects and
with which accounts. At 127.0.0.1 that is every program on this computer.

`pacer projects` joins projects. What each means and which fields it has:
https://github.com/EricAndrechek/Pacer/blob/main/core/docs/settings.md
";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    Help,
    List,
    Get(String),
    Set(String, Vec<String>),
    Unset(String),
    Path,
    Token(Token),
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let (task, json) = read(words)?;
    if task == Task::Help {
        return Ok(HELP.to_owned());
    }
    let (name, change) = match &task {
        Task::Help | Task::List => {
            let pacer = Pacer::for_limits(Arc::new(SystemClock))?;
            // First: what was changed in it is what holds.
            let file = settings_file::follow(&pacer);
            let all = pacer.answers(|answers| answers.settings())?;
            let name = SettingName::ApiPort.word();
            let port = all.settings.iter().find(|it| it.name == name);
            let port = port::port(&pacer, port.and_then(|it| it.value.as_ref()));
            let all = all.with_port(&port).with_file(file);
            // In a Mac app that has not carried its own switches, nothing is sent yet.
            let all = pacer_daemon::switches_as_done(all, is_carried());
            return Ok(if json {
                to_json(&all) + "\n"
            } else {
                list(&all)
            });
        }
        Task::Path => {
            let (path, warning) = settings_file::path()?;
            if let Some(warning) = warning {
                let _ = writeln!(io::stderr(), "{}", plain(&warning));
            }
            return Ok(match json {
                true => to_json(&serde_json::json!({ "path": path })) + "\n",
                false => format!("{}\n", plain(&path)),
            });
        }
        Task::Token(task) => return port::token(*task, json),
        Task::Get(name) => (name, None),
        Task::Set(name, said) => (name, Some(said)),
        Task::Unset(name) => (name, Some(&vec![])),
    };
    let (pacer, word, about) = named(name)?;
    if change.is_none() {
        settings_file::follow(&pacer);
    }
    let is_new = change.is_some_and(|said| !said.is_empty());
    let value = match change.filter(|_| is_new) {
        Some(said) => Some(value(
            said,
            now(&pacer, &word, &about, None)?.setting.value,
        )?),
        None => None,
    };
    // Accounts are stored by another name than they are called here.
    let understood = pacer.answers(|answers| answers.understand(&word, about.clone(), value))?;
    let (name, value) = understood.map_err(|why| Failure::misused(wrong(&why)))?;
    if change.is_some() {
        pacer.set(&name, value.as_ref())?;
    }
    let now = now(&pacer, &word, &about, Some(&name))?;
    Ok(match (json, change) {
        (true, _) => to_json(&now) + "\n",
        (false, Some(_)) => line(&now.setting),
        (false, None) => match &now.setting.value {
            Some(value) => format!("{value}\n"),
            None => {
                let name = plain(&typed(&now.setting));
                return Err(Failure::no_answer(format!("Nothing was set for {name}.")));
            }
        },
    })
}

/// Whether the switches of reports hold here yet: until a Mac app has carried its own,
/// nothing is sent, and they are shown so.
fn is_carried() -> bool {
    locations().map_or(true, |here| reports::is_carried(&here))
}

/// A sentence of the API's, as one of a command's.
fn wrong(why: &str) -> String {
    format!(
        "That makes no sense: {}. `pacer config --help` has the names.",
        why.trim_end()
    )
}

fn now(
    pacer: &Pacer,
    word: &str,
    about: &[String],
    name: Option<&SettingName>,
) -> Result<OneSetting, Failure> {
    let name = match name {
        Some(name) => name.clone(),
        None => {
            let understood = pacer.answers(|it| it.understand(word, about.to_vec(), None))?;
            understood.map_err(|why| Failure::misused(wrong(&why)))?.0
        }
    };
    let mut now = pacer.answers(|answers| answers.one_setting(&name))?;
    pacer_daemon::switch_as_done(&mut now.setting, is_carried());
    Ok(match name {
        SettingName::ApiPort => {
            let port = port::port(pacer, now.setting.value.as_ref());
            now.with_port(&port)
        }
        _ => now,
    })
}

/// The word and what comes after it, with the id of a project where somebody typed its name.
/// Only for that the projects have to be known.
fn named(name: &str) -> Result<(Pacer, String, Vec<String>), Failure> {
    let mut parts = name.split('/').map(decoded);
    let word = parts.next().unwrap_or_default();
    let mut about: Vec<_> = parts.collect();
    let is_about_one = ["project.color", "project.budget"].contains(&word.as_str());
    let project = about.join("/");
    // One that is not here, as of another computer, has to be typed as it is.
    let is_id = ["git:", "folder:"].iter().any(|it| project.starts_with(it));
    let pacer = match is_about_one && !about.is_empty() && !is_id {
        true => {
            let pacer = with_projects()?;
            about = vec![one_called(&known(&pacer)?, &project)?.to_string()];
            pacer
        }
        false => Pacer::for_limits(Arc::new(SystemClock))?,
    };
    Ok((pacer, word, about))
}

/// What was typed, on top of what holds where it names fields.
fn value(said: &[String], now: Option<Value>) -> Result<Value, Failure> {
    let switch = |word: &str| ["off", "on"].iter().position(|it| *it == word);
    if let [one] = said {
        if let Some(on) = switch(one) {
            let on = Value::Bool(on == 1);
            return Ok(match now {
                Some(Value::Object(mut fields)) => {
                    fields.insert("on".to_owned(), on);
                    fields.into()
                }
                _ => on,
            });
        }
        if let Ok(value) = serde_json::from_str(one) {
            return Ok(value);
        }
    }
    let mut fields = match now {
        Some(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    for word in said {
        if let Some(on) = switch(word) {
            fields.insert("on".to_owned(), Value::Bool(on == 1));
            continue;
        }
        let Some((field, value)) = word.split_once('=') else {
            let word = plain(word);
            return Err(Failure::misused(format!(
                "“{word}” is neither JSON, nor `on` or `off`, nor FIELD=VALUE."
            )));
        };
        if value.is_empty() {
            fields.remove(field);
            continue;
        }
        let value = match switch(value) {
            Some(on) => Value::Bool(on == 1),
            None => serde_json::from_str(value).unwrap_or_else(|_| value.into()),
        };
        fields.insert(field.to_owned(), value);
    }
    Ok(fields.into())
}

/// As it can be typed after `pacer config get`.
fn typed(setting: &Setting) -> String {
    let path = setting_path(setting.name, &setting.about);
    path.trim_start_matches(SETTING).to_owned()
}

fn line(setting: &Setting) -> String {
    let name = plain(&typed(setting));
    let mut line = match &setting.value {
        Some(value) => format!("{name} = {}\n", plain(&value.to_string())),
        None if setting.name == SettingName::UpdateAutomatic.word() => {
            format!("{name}: as Pacer was installed, see `pacer update --automatic`\n")
        }
        None => format!("{name}: nothing is set\n"),
    };
    if let Some(problem) = &setting.problem {
        let _ = writeln!(line, "    What was set cannot be used: {problem}.");
    }
    for note in port::notes(setting) {
        let _ = writeln!(line, "    {}", plain(&note));
    }
    line
}

fn list(all: &Settings) -> String {
    let (said, rest): (Vec<_>, Vec<_>) = all.settings.iter().partition(|it| it.said_at.is_some());
    let mut out = String::new();
    for setting in &said {
        out += &line(setting);
    }
    if !said.is_empty() {
        out.push('\n');
    }
    out += "Where nothing is set:\n";
    for setting in rest {
        out += &line(setting);
    }
    if let Some(file) = &all.file {
        let _ = write!(
            out,
            "\nAll that is set is kept in {} too.\n",
            plain(&file.path)
        );
        for problem in settings_file::problems(file) {
            let _ = writeln!(out, "    {}", plain(&problem));
        }
    }
    out
}

fn read(words: Vec<OsString>) -> Result<(Task, bool), Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let (mut said, mut json) = (vec![], false);
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok((Task::Help, false)),
            Long("json") => json = true,
            Word(word) => said.push(word.string().map_err(misused)?),
            other => return Err(misused(other.unexpected())),
        }
    }
    let words: Vec<_> = said.iter().map(String::as_str).collect();
    let task = match words[..] {
        [] | ["list"] => Task::List,
        ["path"] => Task::Path,
        ["get", name] => Task::Get(name.to_owned()),
        ["unset", name] => Task::Unset(name.to_owned()),
        ["token"] => Task::Token(Token::Look),
        ["token", "make"] => Task::Token(Token::Make),
        ["token", "set"] => Task::Token(Token::Set),
        ["token", "remove"] => Task::Token(Token::Remove),
        // Not with what was typed: it may be the token.
        ["token", ..] => {
            return Err(Failure::misused(
                "`pacer config token` takes nothing, `make`, `set` or `remove`. The token itself \
                 comes from the input: `pacer config token set < FILE`.",
            ));
        }
        ["set", name, _, ..] => Task::Set(name.to_owned(), said[2..].to_vec()),
        _ => {
            return Err(Failure::misused(
                "`pacer config` takes nothing, `get NAME`, `set NAME VALUE`, `unset NAME`, `path` \
                 or `token`.",
            ));
        }
    };
    Ok((task, json))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_was_asked_is_read() {
        let parse = |line: &str| read(line.split_whitespace().map(OsString::from).collect());
        let name = || "alert.reset".to_owned();
        for (line, task) in [
            ("", (Task::List, false)),
            ("--json", (Task::List, true)),
            ("get alert.reset", (Task::Get(name()), false)),
            ("unset alert.reset", (Task::Unset(name()), false)),
            ("token", (Task::Token(Token::Look), false)),
            ("token make", (Task::Token(Token::Make), false)),
            (
                "set alert.reset a=1 b=2",
                (
                    Task::Set(name(), vec!["a=1".to_owned(), "b=2".to_owned()]),
                    false,
                ),
            ),
        ] {
            assert_eq!(parse(line), Ok(task), "{line}");
        }
        for line in ["get", "set alert.reset", "alert.reset", "--all", "get a b"] {
            assert_eq!(parse(line).expect_err(line).code, 1, "{line}");
        }
        // Never here: the shell keeps it, and everybody can see it.
        let failure = parse("token set hunter2").unwrap_err();
        assert!(failure.code == 1 && !failure.message.contains("hunter2"));
        assert!(HELP.lines().all(|line| line.chars().count() <= 80));
    }

    #[test]
    fn a_value_is_json_or_a_switch_or_some_fields() {
        let typed = |said: &str, now: Value| {
            let said: Vec<_> = said.split(' ').map(str::to_owned).collect();
            value(&said, Some(now).filter(|now| !now.is_null()))
        };
        let budget = json!({ "on": true, "day_usd": 20.0, "icon": "x" });
        for (said, now, value) in [
            ("on", json!(false), json!(true)),
            (
                "off",
                budget.clone(),
                json!({ "on": false, "day_usd": 20.0, "icon": "x" }),
            ),
            (
                r##"{"hex":"#2f80ed"}"##,
                json!({ "hex": "#000000" }),
                json!({ "hex": "#2f80ed" }),
            ),
            ("1766300000000", Value::Null, json!(1_766_300_000_000_i64)),
            (
                "day_usd= week_usd=80 on=off",
                budget,
                json!({ "on": false, "week_usd": 80, "icon": "x" }),
            ),
            (
                "on port=7300",
                json!({ "address": "127.0.0.1", "on": false, "port": 7223 }),
                json!({ "address": "127.0.0.1", "on": true, "port": 7300 }),
            ),
            (
                "name=Acme at=[75,90]",
                Value::Null,
                json!({ "name": "Acme", "at": [75, 90] }),
            ),
        ] {
            assert_eq!(typed(said, now), Ok(value), "{said}");
        }
        assert_eq!(typed("maybe", json!(true)).unwrap_err().code, 1);
    }
}
