//! `pacer sessions`: where work goes on. For an agent that asks whether somebody else works
//! on the same thing, and for whoever wonders what draws on a limit.

use std::fmt::Write;
use std::path::Path;

use pacer_api::{Activity, SessionRow};
use pacer_engine::{NEVER, Work};
use pacer_platform_native::git::branch;
use pacer_ports::WriterRole;

use crate::args::SessionsArgs;
use crate::open::Pacer;
use crate::usage::{LOOKING_FOR_PROJECTS, PATIENCE};
use crate::{Failure, gate, safe};

pub fn run(asked: &SessionsArgs) -> Result<String, Failure> {
    let pacer = Pacer::for_usage()?;
    // What could not be read is missing here, and this is no place to say more of it.
    pacer.catch_up(&Work {
        agents: &pacer.agents,
        writer: WriterRole::Command,
        changed: None,
        pushed: &[],
        stopping: &NEVER,
        patience: PATIENCE,
        looking: LOOKING_FOR_PROJECTS,
    });
    let mut sessions = pacer.answers(|answers| answers.sessions(None, None))?;
    if let Some(account) = &asked.account {
        sessions
            .sessions
            .retain(|row| login(row).is_some_and(|login| login.starts_with(account)));
    }
    let branch_of = |folder: &str| branch(Path::new(folder));
    Ok(safe::for_terminal(&told(&sessions.sessions, &branch_of)))
}

/// The one that it draws on now, which can be another than the one of its last request.
fn login(row: &SessionRow) -> Option<&str> {
    let login = row.current_account_id.as_ref();
    login.or(row.account_id.as_ref()).map(String::as_str)
}

/// The columns are those of 0.9.
fn told(rows: &[SessionRow], branch_of: &dyn Fn(&str) -> Option<String>) -> String {
    const WIDEST: usize = 34;
    let mut out = String::new();
    for row in rows {
        let activity = match row.activity {
            Activity::Active => "active",
            Activity::Recent => "recent",
            Activity::Idle => "idle",
        };
        let folder = row.project_path.as_deref().unwrap_or_default();
        let project = row.project.as_deref().unwrap_or("?");
        let branch = branch_of(folder).filter(|_| !folder.is_empty());
        let mut place = match branch {
            Some(branch) => format!("{project} ({branch})"),
            None => project.to_owned(),
        };
        // It would push the other columns out of line, and the folder is there too.
        if place.chars().count() > WIDEST {
            place = place.chars().take(WIDEST - 1).chain(['…']).collect();
        }
        let login = login(row).map(gate::short).unwrap_or_default();
        let model = row.model.as_deref().unwrap_or("?");
        let mut line = format!("{activity:<7} {login:<9} {place:<WIDEST$} {model:<18} {folder}");
        if let Some(repository) = &row.repository {
            let _ = write!(line, "  ← {repository}");
        }
        out += line.trim_end();
        out.push('\n');
    }
    if out.is_empty() {
        "No sessions in the last hour.\n".clone_into(&mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use pacer_api::Moment;
    use pacer_domain::UtcMs;

    use super::*;

    fn row(project: &str, activity: Activity) -> SessionRow {
        SessionRow {
            session_id: "s1".into(),
            account_id: Some("0a1b2c3d-4e5f-4061-8293-a4b5c6d7e8f9".into()),
            current_account_id: None,
            model: Some("claude-opus-5-5".into()),
            project_path: Some(format!("/home/alice/{project}")),
            project: Some(project.into()),
            repository: Some(format!("https://git.example/acme/{project}")),
            last_active_at: Moment(UtcMs(1_798_160_523_004)),
            activity,
        }
    }

    #[test]
    fn a_line_says_who_where_and_with_what() {
        let mut other = row("a-project-with-a-very-long-name", Activity::Recent);
        other.current_account_id = Some("ffffffff-0000-4000-8000-000000000000".into());
        other.repository = None;
        let lost = SessionRow {
            project: None,
            project_path: None,
            model: None,
            account_id: None,
            ..row("", Activity::Recent)
        };
        let rows = [row("globex", Activity::Active), other, lost];
        let branch = |folder: &str| Some(if folder.is_empty() { "x" } else { "main" }.to_owned());
        assert_eq!(
            told(&rows, &branch),
            "active  0a1b2c3d  globex (main)                      claude-opus-5-5    \
             /home/alice/globex  ← https://git.example/acme/globex\n\
             recent  ffffffff  a-project-with-a-very-long-name (… claude-opus-5-5    \
             /home/alice/a-project-with-a-very-long-name\n\
             recent            ?                                  ?                    \
             ← https://git.example/acme/\n"
        );
        assert_eq!(told(&[], &branch), "No sessions in the last hour.\n");
    }
}
