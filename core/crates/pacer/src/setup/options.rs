//! What was asked of `pacer setup`.

use std::ffi::OsString;

use lexopt::prelude::{Long, Short};

use crate::Failure;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // each is one word of the command
pub struct Options {
    pub yes: bool,
    /// The answer is for a program, which asks the person itself.
    pub json: bool,
    pub remove: bool,
    /// The plugin that hears the limits. `None` leaves it to what was said before, and has it
    /// where nothing was.
    pub limits: Option<bool>,
    /// The plugin that pauses work. `None` leaves it as it is.
    pub agents: Option<bool>,
    /// `None` leaves it to what Pacer sees.
    pub statusline: Option<bool>,
    /// Whether Claude Code tells Pacer of each request. `None` leaves it to what was said
    /// before.
    pub background_requests: Option<bool>,
    /// Whether Pacer says by itself that a limit fills. `None` leaves it as it is.
    pub alerts: Option<bool>,
    pub no_service: bool,
    pub no_linger: bool,
    /// Put back copies and a service of an older version than the ones that are there.
    pub downgrade: bool,
}

/// Where the service's file and Pacer's own folder are.
const PLACES: [&str; 2] = if cfg!(target_os = "macos") {
    [
        "~/Library/LaunchAgents/com.ericandrechek.pacer.core.plist",
        "~/Library/Application Support/pacer-core",
    ]
} else {
    [
        "~/.config/systemd/user/pacer.service",
        "~/.local/share/pacer",
    ]
};

pub fn help() -> String {
    let [service, own] = PLACES;
    format!(
        "\
{HELP}
It changes ~/.claude/settings.json, or the one in CLAUDE_CONFIG_DIR. The service
is {service}.
Everything else is in Pacer's own folder,
{own}.

Exit code 0: done, or nothing to do. 1: the command makes no sense, or all was
done and the background service does not answer. 2: something was not done, and
the text says what.
"
    )
}

const HELP: &str = "\
pacer setup [options]: connects Pacer to Claude Code, and keeps it up to date in
the background where the system can do that. It shows what it would change and
asks once. Running it again changes nothing that is right already.

  --yes             changes it without asking, for scripts that set up computers
  --json            says what there is and what it would change as JSON, and
                    changes nothing. With --yes it does it and says how it went.
                    core/docs/setup.md in Pacer's repository has the fields.
  --remove          puts everything back as it was. Your history stays.

  --no-limits       leaves out the plugin that tells Pacer of your limits, or
                    turns it off again. --limits has it again.
  --agents          also pauses Claude before a limit: a second plugin tells the
                    agent to commit and stop, and starts it again when there is
                    room. Setup asks about it once. Without a yes it is off.
  --no-agents       turns that plugin off again
  --statusline      also reads the limits from what Claude Code gives to the
                    statusline, in front of yours and without changing it. Setup
                    offers this by itself where the plugin cannot work.
  --no-statusline   does not offer it
  --no-background-requests
                    leaves out what is in no transcript: the requests that
                    Claude Code makes for titles and summaries, and how long
                    answers took. It tells the background service of them, by
                    OpenTelemetry. --background-requests has it again.
  --alerts          also tells you when a limit fills, and what else you want to
                    know (`pacer config`). On a Mac, macOS asks you first.
  --no-alerts       turns that off again
  --no-service      adds no background service. Every command then takes in what
                    is new before it answers.
  --no-linger       does not ask systemd to run the service while you are logged
                    out. On a Mac there is nothing to ask.
  --downgrade       puts this version's plugin and service in place of a newer
                    one's. Without it setup stops: an older program is not the
                    one to set up what a newer one has.
";

/// `None` for someone who only wants to know.
pub fn read(words: Vec<OsString>) -> Result<Option<Options>, Failure> {
    let mut words = lexopt::Parser::from_args(words);
    let mut options = Options::default();
    while let Some(word) = words.next().map_err(misused)? {
        match word {
            Short('h') | Long("help") => return Ok(None),
            Short('y') | Long("yes") => options.yes = true,
            Long("json") => options.json = true,
            Long("remove") => options.remove = true,
            Long("limits") => options.limits = Some(true),
            Long("no-limits") => options.limits = Some(false),
            Long("agents") => options.agents = Some(true),
            Long("no-agents") => options.agents = Some(false),
            Long("statusline") => options.statusline = Some(true),
            Long("no-statusline") => options.statusline = Some(false),
            Long("background-requests") => options.background_requests = Some(true),
            Long("no-background-requests") => options.background_requests = Some(false),
            Long("alerts") => options.alerts = Some(true),
            Long("no-alerts") => options.alerts = Some(false),
            Long("no-service") => options.no_service = true,
            Long("no-linger") => options.no_linger = true,
            Long("downgrade") => options.downgrade = true,
            other => return Err(misused(other.unexpected())),
        }
    }
    let only_remove = Options {
        yes: options.yes,
        remove: true,
        ..Options::default()
    };
    if options.remove && options != only_remove {
        return Err(Failure::misused(
            "--remove takes everything back, so no other option but --yes goes with it.",
        ));
    }
    // Whether it may show any is a question of the system's, with an answer to wait for.
    if options.json && options.alerts.is_some() {
        return Err(Failure::misused(
            "--json is about Claude Code and Pacer's own files, so --alerts does not go with it.",
        ));
    }
    Ok(Some(options))
}

fn misused(error: lexopt::Error) -> Failure {
    Failure::misused(format!("{error}. `pacer setup --help` says what there is."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(line: &str) -> Result<Option<Options>, Failure> {
        read(line.split_whitespace().map(OsString::from).collect())
    }

    #[test]
    fn options_are_read() {
        assert_eq!(options(""), Ok(Some(Options::default())));
        assert_eq!(options("--yes --help"), Ok(None));
        let on = options("--alerts --no-limits").unwrap().unwrap();
        assert_eq!((on.alerts, on.limits), (Some(true), Some(false)));
        let all = "--yes --json --limits --agents --no-statusline --no-background-requests --no-service \
                   --no-linger";
        let all = options(all);
        assert_eq!(
            all,
            Ok(Some(Options {
                yes: true,
                json: true,
                remove: false,
                limits: Some(true),
                agents: Some(true),
                statusline: Some(false),
                background_requests: Some(false),
                alerts: None,
                no_service: true,
                no_linger: true,
                downgrade: false,
            }))
        );
        for line in [
            "--frob",
            "now",
            "--yes=no",
            "--remove --agents",
            "--remove --no-alerts",
            "--remove --json",
            "--json --alerts",
        ] {
            assert_eq!(options(line).expect_err(line).code, 1, "{line}");
        }
        assert!(help().lines().all(|line| line.chars().count() <= 80));
    }
}
