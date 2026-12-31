//! The words after `pacer gate` and its like, and the settings they come to.

use std::path::PathBuf;

use lexopt::prelude::{Long, Short, Value, ValueExt};
use pacer_domain::gate::Cap;
use serde::{Deserialize, Serialize};

use super::Env;
use super::words::number;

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
    /// Ends when the program that started it has ended, which `wait` cannot learn
    /// otherwise: nothing is left to read what it says.
    pub end_with_parent: bool,
    /// A `gate` judges the pause on file as a wait holds it (T2), for whoever waits it out
    /// without a wait of its own.
    pub hold: bool,
}

/// `--resume-headroom`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<i64>", into = "Option<i64>")]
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

impl From<Points> for Option<i64> {
    fn from(points: Points) -> Self {
        points.fixed()
    }
}

impl From<Option<i64>> for Points {
    fn from(points: Option<i64>) -> Self {
        points.map_or(Self::Auto, Self::Fixed)
    }
}

/// `--cap`, as it was written: it is told and stored the same way.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum CapText {
    #[default]
    Safe,
    At(String, f64),
}

impl From<CapText> for String {
    fn from(cap: CapText) -> Self {
        cap.text().unwrap_or("safe").to_owned()
    }
}

impl TryFrom<String> for CapText {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::read(&text).ok_or("no such cap")
    }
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
                .and_then(|n| n.parse().ok().map(bounded))
                .unwrap_or(3),
            switch_grace: 600,
            state: None,
            pacing: None,
            refresh: true,
            through_next_pause: false,
            until_pause: false,
            end_with_parent: env.get("PACE_END_WITH_PARENT").is_some(),
            hold: false,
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
                Long("end-with-parent") => {
                    asked.end_with_parent = true;
                    continue;
                }
                Long("until-pause") => {
                    asked.until_pause = true;
                    continue;
                }
                Long("hold") => {
                    asked.hold = true;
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
        if !VALUED.contains(&flag) {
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

/// The flags that take a value: the next word, or what follows `=`.
pub(super) const VALUED: [&str; 14] = [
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

fn wrong(text: impl Into<String>) -> NotRead {
    NotRead::Wrong(text.into())
}

/// More than anybody means, and little enough to count with: a hundred years in seconds.
/// Who writes a larger number wants no end.
const NO_END: i64 = 100 * 365 * 86_400;

/// A number that can be added to others and multiplied.
fn bounded(number: i64) -> i64 {
    number.clamp(-NO_END, NO_END)
}

fn whole(text: &str, flag: &str) -> Result<i64, NotRead> {
    let number = text.parse().map(bounded);
    number.map_err(|_| wrong(format!("{flag} takes a whole number, not '{text}'")))
}

fn points(text: &str, name: &str) -> Result<i64, NotRead> {
    let points = text.parse().ok().filter(|points| *points >= 0);
    points.map(bounded).ok_or_else(|| {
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
    points.map(bounded).map(Points::Fixed).ok_or_else(|| {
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
    seconds.map(bounded).ok_or_else(|| {
        wrong(format!(
            "cannot read duration '{text}' (try 90m, 2h, or plain seconds)"
        ))
    })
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

    /// After an update a wait goes on with the words it was started with, and they are read before
    /// anything else: a word that is no longer taken would end every wait that runs with it. So
    /// this list only grows (`core/docs/gate.md`, "A wait and an update").
    #[test]
    fn what_a_wait_was_ever_started_with_is_still_read() {
        for line in [
            "",
            "--until-pause",
            "--through-next-pause --max-wait 100000",
            "--end-with-parent --no-refresh --hold",
            "--cap safe --margin 5 --eta 10m --window 5h --model opus --account acme0001-main",
            "--cap=85% --resume-headroom 5 --interval 60 --max-wait 21600 --max-age 900 --retries 3",
            "--switch-grace 600 --state state.json --pacing informed",
        ] {
            let mut words = lexopt::Parser::from_args(line.split_whitespace());
            assert!(Options::read(&mut words, &Env::default()).is_ok(), "{line}");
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
        // Review, finding 17.
        let endless = i64::MAX.to_string();
        assert_eq!(duration(&endless), Ok(NO_END));
        assert_eq!(whole(&endless, "--max-wait"), Ok(NO_END));
        assert_eq!(whole("-9223372036854775808", "--max-age"), Ok(-NO_END));
        assert_eq!(points(&endless, "--margin"), Ok(NO_END));
        assert!(duration("soon").is_err());
        assert!(duration("9223372036854775807h").is_err());
    }
}
