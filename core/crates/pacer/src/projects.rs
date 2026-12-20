//! `pacer projects`: which there are, and what only a person can say: that two are one.

use std::ffi::OsString;
use std::fmt::Write;
use std::time::Duration;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_api::{AllProjects, Budget, MaybeOne, Project, to_json};
use pacer_domain::settings::SettingValue;
use pacer_domain::{Extras, ProjectId, ProjectPair};
use pacer_engine::{KnownProjects, NEVER, Work};
use pacer_ports::WriterRole;

use crate::Failure;
use crate::args::misused;
use crate::open::Pacer;
use crate::setup::quoted;
use crate::usage::{fit, plain};

const HELP: &str = "\
pacer projects [--json]: the projects that Pacer knows, where they are, and
which may be one.

  join PROJECT OTHER   PROJECT is part of OTHER from now on, and shown as that
  split PROJECT OTHER  they are two, whatever Pacer works out

A part of a name will do where it fits one project only. Nothing is counted anew
or lost: a join can be split again. `pacer config` sets colors, budgets and
collections.
";

const PATIENCE: Duration = Duration::from_secs(10);
const LOOKING: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    Help,
    List { json: bool },
    Say { a: String, b: String, one: bool },
}

/// What to print.
pub fn run(words: Vec<OsString>) -> Result<String, Failure> {
    let task = read(words)?;
    if task == Task::Help {
        return Ok(HELP.to_owned());
    }
    let pacer = with_projects()?;
    match task {
        Task::Help => Ok(HELP.to_owned()),
        Task::List { json } => {
            let all = pacer.answers(|answers| answers.projects(None))?;
            Ok(if json {
                to_json(&all) + "\n"
            } else {
                list(&all)
            })
        }
        Task::Say { a, b, one } => {
            let known = known(&pacer)?;
            let pair = ProjectPair {
                project: one_called(&known, &a)?,
                other: one_called(&known, &b)?,
                one,
                extras: Extras::default(),
            };
            pacer.set(&pair.name(), Some(&pair.value()))?;
            let (project, other) = (plain(pair.project.as_str()), plain(pair.other.as_str()));
            Ok(match one {
                true => format!("{project} is part of {other} now, and shown as that.\n"),
                false => format!("{project} and {other} are two projects.\n"),
            })
        }
    }
}

/// With every project there is by now, for whoever names one.
pub fn with_projects() -> Result<Pacer, Failure> {
    let pacer = Pacer::for_usage()?;
    pacer.catch_up(&Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        stopping: &NEVER,
        patience: PATIENCE,
        looking: LOOKING,
    });
    Ok(pacer)
}

pub fn known(pacer: &Pacer) -> Result<KnownProjects, Failure> {
    KnownProjects::read(pacer.store.as_ref())
        .map_err(|error| Failure::no_answer(format!("The store could not be read: {error}.")))
}

/// The one project that `word` can mean.
pub fn one_called(known: &KnownProjects, word: &str) -> Result<ProjectId, Failure> {
    let mut found = known.called(word);
    if found.len() == 1 {
        return Ok(ProjectId::new(found.remove(0).id));
    }
    let word = plain(word);
    if found.is_empty() {
        return Err(Failure::misused(format!(
            "There is no project “{word}”. `pacer projects` lists them."
        )));
    }
    let ids: Vec<_> = found.iter().take(8).map(|it| plain(&it.id)).collect();
    Err(Failure::misused(format!(
        "“{word}” can be {}. Type more of one, or all of it.",
        ids.join(", ")
    )))
}

fn list(all: &AllProjects) -> String {
    if all.projects.is_empty() {
        return "No project is known yet.\n".to_owned();
    }
    let mut projects: Vec<_> = all.projects.iter().collect();
    projects.sort_by_key(|it| (it.is.name.to_lowercase(), &it.is.id));
    let mut out = String::new();
    for project in projects {
        about(&mut out, project);
    }
    for (nth, two) in all.suggestions.iter().enumerate() {
        if nth == 0 {
            out += "\nThese may be one project, and only you can say:\n";
        }
        maybe_one(&mut out, two);
    }
    out
}

fn about(out: &mut String, project: &Project) {
    let place = project.is.path.as_ref().or(project.is.repository.as_ref());
    let place = place.unwrap_or(&project.is.id);
    let _ = writeln!(out, "{}  {}", plain(&project.is.name), plain(place));
    for other in &project.also {
        let _ = writeln!(out, "    and {}", plain(other));
    }
    if let Some(budget) = &project.budget {
        let _ = writeln!(out, "    budget: {}", used(budget));
    }
}

fn used(budget: &Budget) -> String {
    let today = budget
        .day_usd
        .map(|most| (budget.used_today_usd, most, "today"));
    let week = budget
        .week_usd
        .map(|most| (budget.used_in_week_usd, most, "in 7 days"));
    let parts = [today, week].into_iter().flatten();
    let parts: Vec<_> = parts
        .map(|(used, most, when)| format!("${used:.2} of ${most:.2} {when}"))
        .collect();
    let off = if budget.on { "" } else { " (off)" };
    parts.join(", ") + off
}

fn maybe_one(out: &mut String, two: &MaybeOne) {
    let [a, b] = [&two.project, &two.other].map(|id| quoted(&plain(id)));
    let _ = writeln!(out, "\n{}", fit(&two.why));
    let _ = writeln!(out, "  pacer projects join {a} {b}");
    let _ = writeln!(out, "  pacer projects split {a} {b}");
}

fn read(words: Vec<OsString>) -> Result<Task, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let (mut said, mut json) = (vec![], false);
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(Task::Help),
            Long("json") => json = true,
            Value(word) => said.push(word.string().map_err(misused)?),
            other => return Err(misused(other.unexpected())),
        }
    }
    let said: Vec<_> = said.iter().map(String::as_str).collect();
    let one = match said[..] {
        [] | ["list"] => return Ok(Task::List { json }),
        ["join", ..] => Some(true),
        ["split", ..] => Some(false),
        _ => None,
    };
    match (one, &said[..]) {
        (Some(one), [_, a, b]) if !json => Ok(Task::Say {
            a: (*a).to_owned(),
            b: (*b).to_owned(),
            one,
        }),
        _ => Err(Failure::misused(
            "`pacer projects` takes nothing, or `join` or `split` and two projects.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Task, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn what_was_asked_is_read() {
        let say = |one| Task::Say {
            a: "fix".to_owned(),
            b: "acme/app".to_owned(),
            one,
        };
        for (line, task) in [
            ("", Task::List { json: false }),
            ("list --json", Task::List { json: true }),
            ("join fix acme/app", say(true)),
            ("split fix acme/app", say(false)),
            ("join --help", Task::Help),
        ] {
            assert_eq!(parse(line), Ok(task), "{line}");
        }
        for line in ["fix", "join fix", "join a b c", "split a b --json", "--all"] {
            assert_eq!(parse(line).expect_err(line).code, 1, "{line}");
        }
        assert!(HELP.lines().all(|line| line.chars().count() <= 80));
    }
}
