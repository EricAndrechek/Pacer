//! What `pacer gate --help` and its like say. Each command has its own few lines: a
//! person who asks about `report` has no use for the rules of `wait`.

use super::options::Task;

/// `--eta` is accepted and not listed: the forecast it needs does not exist yet, and a
/// line in the help would promise it.
const NO_PACER: &str = "no Pacer, or it has read no limits: go on without it";
const REFUSED: &str = "Pacer refused to answer; the message says what to fix";
const WRONG: &str = "a wrong option";
const MODEL: &str =
    "  --model NAME         count only the limits that apply to this model. auto, the
                       default in a session, is the model the session runs; all
                       is every model
";
const ACCOUNT: &str =
    "  --account ID         judge another login than this session's; the start of its
                       id will do. all is every login
";
const WINDOW: &str = "  --window TEXT        only the limits with this in their name, such as 5h
";
const CAP: &str = "  --cap N              stop at N percent instead of at the safe limit
  --margin N           stop N points sooner
";
const MAX_AGE: &str = "  --max-age SECONDS    how long an answer on file holds (900)
";
const STATE: &str = "  --state FILE         where the answer is kept (a file in ~/.claude/pace for
                       each session)
";
const PACING: &str =
    "  --pacing gate        say go or pause only, without percentages: the usual in a
                       session
  --pacing informed    with the percentages
";
const WAIT: &str = "  --max-wait SECONDS   the furthest reset it sleeps until (21600, six hours)
  --interval SECONDS   how often it looks (15)
  --resume-headroom N  how many points of room another login needs before work
                       moves to it
  --switch-grace SEC   how long it waits for a switch to another login (600)
  --until-pause        end when a pause begins instead, exit 10
  --end-with-parent    end when the program that started it ends (exit 30)
  --through-next-pause wait for a pause to begin, and then for it to end
";
const HOLD: &str =
    "  --hold               a pause on file stands at the limit it began at: one that
                       rises because everyone stopped is no room
";
const NO_REFRESH: &str = "  --no-refresh         do not look again when the answer on file is old
";

pub fn text(task: Task) -> String {
    let (lines, exits, options): (&str, &[(u8, &str)], Vec<&str>) = match task {
        Task::Gate => (
            "\
pacer gate: says whether to go on or to stop before a usage limit. It prints
`pace: GO` or `pace: PAUSE` with the reason, and keeps the answer for
`pacer status`.",
            &[
                (0, "go"),
                (10, "pause"),
                (2, NO_PACER),
                (4, REFUSED),
                (1, WRONG),
            ],
            vec![MODEL, ACCOUNT, WINDOW, CAP, MAX_AGE, STATE, PACING, HOLD],
        ),
        Task::Status => (
            "\
pacer status: the answer that `pacer gate` left on file, so that many readers
can share one look. If it is old, the first reader looks again, for all of them.",
            &[
                (0, "go"),
                (10, "pause"),
                (
                    3,
                    "no answer on file, or one that cannot be used: run `pacer gate`",
                ),
                (1, WRONG),
            ],
            vec![MODEL, ACCOUNT, CAP, MAX_AGE, STATE, PACING, NO_REFRESH],
        ),
        Task::Wait => (
            "\
pacer wait: returns when work can go on, and at once if nothing is paused.
During a pause it sleeps until the limit resets or another login has room, and
then says why it woke. Run it in the background: its end wakes the agent that
started it.",
            &[
                (
                    0,
                    "there is room: go on (with --until-pause: no pause began)",
                ),
                (10, "with --until-pause: a pause began"),
                (20, "the reset is too far off to wait for: stop"),
                (
                    30,
                    "with --end-with-parent: the program that started it ended",
                ),
                (2, NO_PACER),
                (4, REFUSED),
                (1, WRONG),
            ],
            vec![MODEL, ACCOUNT, WINDOW, CAP, MAX_AGE, STATE, PACING, WAIT],
        ),
        Task::Safecap => (
            "\
pacer safecap: for each limit, the percent at which work stops. One line
each, for scripts.",
            &[(0, "printed"), (2, NO_PACER), (4, REFUSED), (1, WRONG)],
            vec![MODEL, ACCOUNT, WINDOW, CAP],
        ),
        Task::Report => (
            "\
pacer report: every limit, with how much is used, how fast, and when it resets.
For people.",
            &[(0, "printed"), (2, NO_PACER), (4, REFUSED), (1, WRONG)],
            vec![MODEL, ACCOUNT, WINDOW],
        ),
        Task::Accounts => (
            "\
pacer accounts: each login that is signed in, with its plan, its sessions, its
limits, and whether work could move to it. For people.",
            &[(0, "printed"), (2, NO_PACER), (4, REFUSED), (1, WRONG)],
            vec![],
        ),
        Task::Json => (
            "\
pacer json: the same as `pacer report`, as JSON, for programs.",
            &[(0, "printed"), (2, NO_PACER), (4, REFUSED), (1, WRONG)],
            vec![MODEL, ACCOUNT, WINDOW],
        ),
    };
    let options = if options.is_empty() {
        String::new()
    } else {
        format!("\nOptions:\n{}", options.concat())
    };
    let exits: Vec<_> = exits
        .iter()
        .map(|(code, meaning)| format!("  {code:<3} {meaning}\n"))
        .collect();
    format!("{lines}\n\nExit codes:\n{}{options}", exits.concat())
}
