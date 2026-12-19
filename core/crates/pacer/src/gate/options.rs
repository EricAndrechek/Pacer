//! The words after `pacer gate` and its like, and the settings they come to.

use std::path::PathBuf;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_domain::gate::{Bar, Cap, Model};

use super::Env;
use super::file::Entry;
use super::words::{human, number};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Gate,
    Status,
    Wait,
    Safecap,
    Report,
    Accounts,
    Json,
}

impl Task {
    pub fn named(word: &str) -> Option<Self> {
        Some(match word {
            "gate" => Self::Gate,
            "status" => Self::Status,
            "wait" => Self::Wait,
            "safecap" => Self::Safecap,
            "report" => Self::Report,
            "accounts" => Self::Accounts,
            "json" => Self::Json,
            _ => return None,
        })
    }
}

pub const HELP: &str = "\
pacer gate, status, wait, safecap, report, accounts, json: stop before a rate
limit does, and go on when there is room.

  pacer gate      reads the limits, says go or pause, and keeps the verdict
  pacer status    the verdict on file, for many readers at once; gates again when
                  it is old, unless --no-refresh is there
  pacer wait      sleeps until the pause is over. In the background, the end of
                  it wakes the agent that runs it.
                  --until-pause ends when a pause begins
                  --through-next-pause waits for one to begin, and to end
  pacer safecap   at how many percent each window makes work stop
  pacer report    every window, for people; `accounts` by login; `json` for
                  programs

Exit codes: 0 go, 10 pause, 2 no Pacer (go on without it), 3 no verdict, 4 not
set up, 20 the limit resets too far off to wait for (stop), 1 a wrong word.

  --model NAME         whose windows count: a name, auto (what the session runs),
                       or all. In a session, auto.
  --account ID         another login than the session's; the start of its id will
                       do. all is every login.
  --window TEXT        only windows with this in their name
  --cap N              stop at N percent instead of at the safe limit
  --margin N           stop N points sooner
  --max-age SECONDS    how long a verdict holds (900)
  --state FILE         where it is kept (~/.claude/pace/, one for each session)
  --pacing gate        go and stop only, without percentages: usual in a session
  --pacing informed    with them

and for wait:
  --max-wait SECONDS   the furthest reset it sleeps to (21600)
  --interval SECONDS   between two looks (15)
  --resume-headroom N  how many points a new login needs before work moves to it
  --switch-grace S     how long it waits for a switch of login (600)

--eta, the pause before a limit that is coming, needs a forecast. This Pacer has
none yet, and says so.
";

/// What was said on the command line or in the environment. `None` is what was not.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub cap: Option<CapText>,
    pub margin: Option<i64>,
    pub eta: Option<i64>,
    pub window: Option<String>,
    pub model: Option<String>,
    pub headroom: Option<Points>,
    /// Empty when the session decides, or `all`.
    pub account: String,
    pub interval: Option<i64>,
    pub max_wait: i64,
    pub max_age: i64,
    pub retries: i64,
    pub switch_grace: i64,
    pub state: Option<PathBuf>,
    pub pacing: Option<String>,
    pub refresh: bool,
    pub through_next_pause: bool,
    pub until_pause: bool,
}

/// `--resume-headroom`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Points {
    #[default]
    Auto,
    Fixed(i64),
}

impl Points {
    pub fn fixed(self) -> Option<i64> {
        match self {
            Self::Auto => None,
            Self::Fixed(points) => Some(points),
        }
    }
}

/// `--cap`, as it was written: it is told and stored the same way.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum CapText {
    #[default]
    Safe,
    At(String, f64),
}

impl CapText {
    /// 90 and `90%` are one thing, and nobody can want more than everything.
    pub fn read(text: &str) -> Option<Self> {
        if text == "safe" {
            return Some(Self::Safe);
        }
        let text = text.strip_suffix('%').unwrap_or(text);
        let value: f64 = text.parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        let plain = text
            .split_once('.')
            .map_or(digits(text), |(whole, part)| digits(whole) && digits(part));
        Some(match value.min(100.0) {
            value if plain && value < 100.0 => Self::At(text.to_owned(), value),
            value => Self::At(number(value), value),
        })
    }

    pub fn value(&self) -> Option<f64> {
        match self {
            Self::Safe => None,
            Self::At(_, value) => Some(*value),
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Safe => None,
            Self::At(text, _) => Some(text),
        }
    }

    pub fn recorded(&self) -> Cap {
        self.value().map_or(Cap::Safe, Cap::At)
    }
}

/// What stopped the reading of a command line.
#[derive(Debug, PartialEq, Eq)]
pub enum NotRead {
    /// They want to know how it works.
    Help,
    Wrong(String),
}

impl From<lexopt::Error> for NotRead {
    fn from(error: lexopt::Error) -> Self {
        Self::Wrong(match error {
            lexopt::Error::MissingValue { option } => {
                format!("{} needs a value", option.unwrap_or_default())
            }
            lexopt::Error::UnexpectedOption(option) => format!("unknown flag: {option}"),
            lexopt::Error::UnexpectedArgument(word) => {
                format!("unknown flag: {}", word.to_string_lossy())
            }
            error => error.to_string(),
        })
    }
}

impl Options {
    pub fn read(words: &mut lexopt::Parser, env: &Env) -> Result<Self, NotRead> {
        let of_env = |name: &str| env.get(name).map(str::to_owned);
        let mut asked = Self {
            cap: None,
            margin: None,
            eta: None,
            window: None,
            model: of_env("PACE_MODEL"),
            headroom: None,
            account: of_env("PACE_ACCOUNT").unwrap_or_default(),
            interval: None,
            max_wait: 21_600,
            max_age: 900,
            retries: env
                .get("PACE_RETRIES")
                .and_then(|n| n.parse().ok())
                .unwrap_or(3),
            switch_grace: 600,
            state: None,
            pacing: None,
            refresh: true,
            through_next_pause: false,
            until_pause: false,
        };
        while let Some(word) = words.next()? {
            let flag = match word {
                Short('h') => return Err(NotRead::Help),
                Long("help") => return Err(NotRead::Help),
                Long("no-refresh") => {
                    asked.refresh = false;
                    continue;
                }
                Long("through-next-pause") => {
                    asked.through_next_pause = true;
                    continue;
                }
                Long("until-pause") => {
                    asked.until_pause = true;
                    continue;
                }
                Long(flag) => format!("--{flag}"),
                Short(flag) => return Err(wrong(format!("unknown flag: -{flag}"))),
                Value(word) => return Err(wrong(format!("unknown flag: {}", word.display()))),
            };
            asked.take(&flag, words)?;
        }
        if asked.until_pause && asked.through_next_pause {
            // Opposite ends of a pause: one exits when it starts, the other when it is
            // over.
            return Err(wrong(
                "--until-pause exits at the pause and --through-next-pause after it: run them \
                 as two waits",
            ));
        }
        if asked.margin.is_none()
            && let Some(text) = env.get("PACE_MARGIN")
        {
            asked.margin = Some(points(text, "PACE_MARGIN")?);
        }
        if asked.headroom.is_none()
            && let Some(text) = env.get("PACE_RESUME_HEADROOM")
        {
            asked.headroom = Some(room(text, "PACE_RESUME_HEADROOM")?);
        }
        Ok(asked)
    }

    fn take(&mut self, flag: &str, words: &mut lexopt::Parser) -> Result<(), NotRead> {
        let known = [
            "--cap",
            "--margin",
            "--eta",
            "--window",
            "--model",
            "--resume-headroom",
            "--account",
            "--interval",
            "--max-wait",
            "--max-age",
            "--retries",
            "--switch-grace",
            "--state",
            "--pacing",
        ];
        if !known.contains(&flag) {
            return Err(wrong(format!("unknown flag: {flag}")));
        }
        // Whatever comes next is its value, even when it starts like a flag: then what
        // is wrong with it can be said.
        let text = words.value()?.string()?;
        match flag {
            "--cap" => {
                let cap = CapText::read(&text).ok_or_else(|| {
                    wrong(format!(
                        "--cap takes a percentage from 0 to 100, or safe, not '{text}'"
                    ))
                })?;
                self.cap = Some(cap);
            }
            "--margin" => self.margin = Some(points(&text, flag)?),
            "--eta" => self.eta = Some(duration(&text)?),
            "--window" => self.window = Some(text),
            "--model" => self.model = Some(text),
            "--resume-headroom" => self.headroom = Some(room(&text, flag)?),
            "--account" => self.account = text,
            "--interval" => self.interval = Some(whole(&text, flag)?.max(5)),
            "--max-wait" => self.max_wait = whole(&text, flag)?,
            "--max-age" => self.max_age = whole(&text, flag)?,
            "--retries" => self.retries = whole(&text, flag)?,
            "--switch-grace" => self.switch_grace = whole(&text, flag)?,
            "--state" => self.state = Some(text.into()),
            _ => self.pacing = Some(text),
        }
        Ok(())
    }
}

fn wrong(text: impl Into<String>) -> NotRead {
    NotRead::Wrong(text.into())
}

fn whole(text: &str, flag: &str) -> Result<i64, NotRead> {
    let number = text.parse();
    number.map_err(|_| wrong(format!("{flag} takes a whole number, not '{text}'")))
}

fn points(text: &str, name: &str) -> Result<i64, NotRead> {
    let points = text.parse().ok().filter(|points| *points >= 0);
    points.ok_or_else(|| {
        wrong(format!(
            "{name} takes a whole number of points, 0 or more, not '{text}'"
        ))
    })
}

fn room(text: &str, name: &str) -> Result<Points, NotRead> {
    if text == "auto" {
        return Ok(Points::Auto);
    }
    let points = text.parse().ok().filter(|points| *points >= 0);
    points.map(Points::Fixed).ok_or_else(|| {
        wrong(format!(
            "{name} takes a whole number of points, 0 or more, or auto, not '{text}'"
        ))
    })
}

/// Seconds, from `90m`, `2h`, `45s` or just a number of them.
fn duration(text: &str) -> Result<i64, NotRead> {
    let (digits, scale) = match text.as_bytes().last() {
        None => return Ok(0),
        Some(b's') => (&text[..text.len() - 1], 1),
        Some(b'm') => (&text[..text.len() - 1], 60),
        Some(b'h') => (&text[..text.len() - 1], 3600),
        Some(_) => (text, 1),
    };
    let seconds = digits
        .parse::<i64>()
        .ok()
        .and_then(|n| n.checked_mul(scale));
    seconds.ok_or_else(|| {
        wrong(format!(
            "cannot read duration '{text}' (try 90m, 2h, or plain seconds)"
        ))
    })
}

/// What a verdict is made by: what was asked, and for a `wait` or a `status` that
/// gates again, what the gate before them was asked.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub cap: CapText,
    pub margin: i64,
    pub eta: i64,
    pub window: String,
    pub headroom: Points,
    pub account: String,
    /// `auto` until it is looked up. Empty or `all` is every model.
    pub model: String,
    /// The model was looked up.
    pub auto: bool,
    /// How that went, for the user.
    pub model_note: String,
}

pub const EVERY_LOGIN: &str = "all";
/// Stands in a verdict for one of several models that run at once.
const UNCLEAR: &str = "__ambiguous__";

impl Settings {
    pub fn of(asked: &Options) -> Self {
        Self {
            cap: asked.cap.clone().unwrap_or_default(),
            margin: asked.margin.unwrap_or(0),
            eta: asked.eta.unwrap_or(0),
            window: asked.window.clone().unwrap_or_else(|| "all".to_owned()),
            headroom: asked.headroom.unwrap_or_default(),
            account: asked.account.clone(),
            model: asked.model.clone().unwrap_or_default(),
            auto: false,
            model_note: String::new(),
        }
    }

    /// In a session, what it runs decides unless the caller says more (W4).
    pub fn default_model(&mut self, asked: &Options, env: &Env) {
        if asked.model.is_none() && env.get("CLAUDE_CODE_SESSION_ID").is_some() {
            self.model = "auto".to_owned();
        }
    }

    pub fn bar(&self) -> Bar {
        Bar {
            cap: self.cap.value(),
            margin: self.margin,
        }
    }

    pub fn model(&self) -> Model {
        match self.model.as_str() {
            "" | "all" => Model::Any,
            UNCLEAR if self.auto => Model::Unclear,
            model => Model::Named(model.to_owned()),
        }
    }

    /// Puts what the session runs in place of `auto`.
    pub fn find_model(&mut self, runs: &[String]) {
        if self.model != "auto" {
            return;
        }
        self.auto = true;
        (self.model, self.model_note) = match runs {
            [] => (
                String::new(),
                "model auto: unknown — every window binds".to_owned(),
            ),
            [model] => (model.clone(), format!("model auto: detected {model}")),
            // A parent and its subagents at once, and nothing here says which one asks.
            several => (
                UNCLEAR.to_owned(),
                format!(
                    "model auto: ambiguous ({}) — account-wide windows only; pass --model to \
                     gate on yours",
                    several.join(",")
                ),
            ),
        };
    }

    /// Takes over what the gate before was asked, but for what `asked` says itself.
    /// Returns what that comes to, in the words of a command line.
    pub fn inherit(&mut self, from: &Entry, asked: Option<&Options>) -> Vec<String> {
        let mut taken = vec![];
        let open = |said: fn(&Options) -> bool| !asked.is_some_and(said);
        if open(|asked| asked.cap.is_some())
            && let Some(cap) = CapText::read(&from.cap())
        {
            if let CapText::At(text, _) = &cap {
                taken.push(format!("--cap {text}"));
            }
            self.cap = cap;
        }
        if open(|asked| asked.margin.is_some())
            && let Some(points) = from.number("margin")
        {
            self.margin = points;
            if points > 0 {
                taken.push(format!("--margin {points}"));
            }
        }
        if open(|asked| asked.headroom.is_some())
            && let Some(points) = from.headroom()
        {
            self.headroom = points;
            if let Some(points) = points.fixed() {
                taken.push(format!("--resume-headroom {points}"));
            }
        }
        if open(|asked| asked.eta.is_some())
            && let Some(seconds) = from.number("eta")
        {
            self.eta = seconds;
            if seconds > 0 {
                taken.push(format!("--eta {}", human(seconds)));
            }
        }
        if open(|asked| asked.model.is_some()) {
            let model = from.text("model");
            if from.is_auto() {
                // Looked up again: what a session runs changes while it waits.
                self.ask_for_model("auto");
                taken.push("--model auto".to_owned());
            } else if asked.is_none() || !model.is_empty() {
                self.ask_for_model(model);
                if !model.is_empty() {
                    taken.push(format!("--model {model}"));
                }
            }
        }
        let window = from.text("window");
        if open(|asked| asked.window.is_some()) && !window.is_empty() {
            self.window = window.to_owned();
            if window != "all" {
                taken.push(format!("--window {window}"));
            }
        }
        // Without it a bare wait would judge this session's login, and take the
        // difference for a switch.
        let account = from.text("accountFlag");
        if self.account.is_empty() && !account.is_empty() {
            self.account = account.to_owned();
            taken.push(format!("--account {account}"));
        }
        taken
    }

    fn ask_for_model(&mut self, model: &str) {
        self.model = model.to_owned();
        self.auto = false;
        self.model_note.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cap_is_kept_as_it_was_written() {
        let at = |text: &str| match CapText::read(text) {
            Some(CapText::At(text, value)) => Some((text, value)),
            _ => None,
        };
        assert_eq!(at("85.0"), Some(("85.0".to_owned(), 85.0)));
        assert_eq!(at("90%"), Some(("90".to_owned(), 90.0)));
        // What would be no number in a verdict on file is written as one.
        assert_eq!(at("+9e1"), Some(("90".to_owned(), 90.0)));
        assert_eq!(at(".5"), Some(("0.5".to_owned(), 0.5)));
        assert_eq!(at("250"), Some(("100".to_owned(), 100.0)));
        for wrong in ["", "-1", "nan", "inf", "9O", "%"] {
            assert_eq!(CapText::read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn durations_are_read() {
        for (text, seconds) in [
            ("90m", 5400),
            ("2h", 7200),
            ("45s", 45),
            ("600", 600),
            ("", 0),
        ] {
            assert_eq!(duration(text), Ok(seconds));
        }
        assert!(duration("soon").is_err());
        assert!(duration("9223372036854775807h").is_err());
    }
}
