//! What somebody asks, as they wrote it behind the `?`.
//!
//! The general questions refuse a word they do not know: an answer about everything would
//! look like the one that was asked for.

use pacer_api::Moment;
use pacer_domain::{Day, Slot, SlotSpan, UtcMs, Zone};
use pacer_ports::{Dim, Grain};

/// The names of what a question can be about, in the order they are told in. Each is a word
/// for `by` and a parameter of its own.
pub const DIMS: [(&str, Dim); 6] = [
    ("agent", Dim::Provider),
    ("account", Dim::Account),
    ("project", Dim::Project),
    ("model", Dim::Model),
    ("session", Dim::Session),
    ("folder", Dim::Folder),
];

/// Where in its project a folder is. Only for `by`.
const SUBFOLDER: &str = "subfolder";

const GRAINS: [(&str, Grain); 5] = [
    ("all", Grain::Whole),
    ("month", Grain::Month),
    ("day", Grain::Day),
    ("hour", Grain::Hour),
    ("quarter", Grain::Slot),
];

pub type Pairs = Vec<(String, String)>;

/// An end of a stretch of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// All of it belongs to the stretch, at either end.
    Day(Day),
    Moment(UtcMs),
}

impl End {
    fn read(name: &str, word: &str) -> Result<Self, String> {
        let day = Day::read(word).map(Self::Day);
        let moment = || Moment::read(word).map(|at| Self::Moment(at.0));
        day.or_else(moment).ok_or_else(|| {
            format!("\"{name}\" is a day, as 2026-12-18, or a moment, as 2026-12-18T09:00:00Z\n")
        })
    }

    fn first(self, zone: &Zone) -> UtcMs {
        match self {
            Self::Day(day) => zone.slots_of(day).from.start(),
            Self::Moment(at) => at,
        }
    }

    /// The first moment after it.
    fn after(self, zone: &Zone) -> UtcMs {
        match self {
            Self::Day(day) => zone.slots_of(day).to.start(),
            Self::Moment(at) => at,
        }
    }
}

/// From when to when, each as far as it is said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stretch {
    from: Option<End>,
    to: Option<End>,
}

impl Stretch {
    /// The first moment and the first one after it.
    pub fn moments(self, zone: &Zone) -> Result<(Option<UtcMs>, Option<UtcMs>), String> {
        let from = self.from.map(|from| from.first(zone));
        let to = self.to.map(|to| to.after(zone));
        // Of two days, one after the other, the first begins where the second one ends.
        let are_days = matches!((self.from, self.to), (Some(End::Day(_)), Some(End::Day(_))));
        match from.zip(to) {
            Some((from, to)) if from > to || (are_days && from == to) => {
                Err("That ends before it begins\n".into())
            }
            _ => Ok((from, to)),
        }
    }

    /// Every slot that some of it is in.
    pub fn slots(self, zone: &Zone) -> Result<Option<SlotSpan>, String> {
        let (from, to) = self.moments(zone)?;
        Ok((from.is_some() || to.is_some()).then(|| SlotSpan {
            from: from.map_or(Slot(i64::MIN), UtcMs::slot),
            to: to.map_or(Slot(i64::MAX), |to| Slot(UtcMs(to.0 - 1).slot().0 + 1)),
        }))
    }
}

/// `/v1/usage`.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub time: Stretch,
    pub grain: Grain,
    pub by: Vec<Dim>,
    /// The folders in `by` are told as where they are in their projects.
    pub subfolders: bool,
    /// Several of one kind add up.
    pub only: Vec<(Dim, String)>,
}

impl Question {
    pub fn read(asked: Pairs) -> Result<Self, String> {
        let mut question = Self {
            time: Stretch::default(),
            grain: Grain::Whole,
            by: Vec::new(),
            subfolders: false,
            only: Vec::new(),
        };
        let mut is_by_folder = false;
        for (name, value) in asked {
            let dim = find(&DIMS, &name);
            match name.as_str() {
                // As where an account is asked for by a script that found none.
                _ if value.is_empty() => {}
                "from" => question.time.from = Some(End::read(&name, &value)?),
                "to" => question.time.to = Some(End::read(&name, &value)?),
                "grain" => {
                    let grain = find(&GRAINS, &value);
                    question.grain = grain.ok_or_else(|| no_such(&name, &value, &GRAINS))?;
                }
                "by" => {
                    for word in value.split(',') {
                        let known = DIMS.into_iter().chain([(SUBFOLDER, Dim::Folder)]);
                        let known: Vec<_> = known.collect();
                        let dim = find(&known, word).ok_or_else(|| no_such(&name, word, &known))?;
                        question.subfolders |= word == SUBFOLDER;
                        is_by_folder |= word == "folder";
                        if !question.by.contains(&dim) {
                            question.by.push(dim);
                        }
                    }
                }
                _ => match dim {
                    Some(dim) => question.only.push((dim, value)),
                    None => {
                        let others = DIMS.map(|(word, _)| word).join(", ");
                        return Err(unknown(&name, &format!("from, to, grain, by, {others}")));
                    }
                },
            }
        }
        if question.subfolders && is_by_folder {
            return Err("\"by\" has \"folder\" or \"subfolder\", not both\n".into());
        }
        Ok(question)
    }

    /// What `dim` of `by` is called.
    pub fn by_word(&self, dim: Dim) -> &'static str {
        match dim {
            Dim::Folder if self.subfolders => SUBFOLDER,
            _ => word(&DIMS, dim),
        }
    }

    pub fn grain_word(&self) -> &'static str {
        word(&GRAINS, self.grain)
    }
}

const LONGEST_STRETCH: i64 = 24 * 60 * 60;

/// `/v1/limits/readings`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReadingsQuestion {
    pub time: Stretch,
    pub account: Option<String>,
    /// All of them where none is named.
    pub windows: Vec<String>,
    /// So many seconds of which the first and the last reading do.
    pub stretch: Option<i64>,
}

impl ReadingsQuestion {
    pub fn read(asked: Pairs) -> Result<Self, String> {
        let mut question = Self::default();
        for (name, value) in asked {
            match name.as_str() {
                _ if value.is_empty() => {}
                "from" => question.time.from = Some(End::read(&name, &value)?),
                "to" => question.time.to = Some(End::read(&name, &value)?),
                "account" => question.account = Some(value),
                "window" => question.windows.push(value),
                "stretch" => question.stretch = Some(seconds(&name, &value)?),
                _ => return Err(unknown(&name, "from, to, account, window, stretch")),
            }
        }
        Ok(question)
    }
}

fn seconds(name: &str, value: &str) -> Result<i64, String> {
    let seconds = value
        .parse()
        .ok()
        .filter(|it| (1..=LONGEST_STRETCH).contains(it));
    seconds.ok_or_else(|| {
        format!("\"{value}\" is no \"{name}\". It takes seconds, up to {LONGEST_STRETCH}\n")
    })
}

fn find<T: Copy>(words: &[(&str, T)], word: &str) -> Option<T> {
    let found = words.iter().find(|(known, _)| *known == word);
    found.map(|(_, meaning)| *meaning)
}

fn word<T: PartialEq>(words: &[(&'static str, T)], meaning: T) -> &'static str {
    let found = words.iter().find(|(_, known)| *known == meaning);
    found.map_or("", |(word, _)| word)
}

fn no_such<T>(name: &str, word: &str, words: &[(&str, T)]) -> String {
    let words: Vec<_> = words.iter().map(|(word, _)| *word).collect();
    format!(
        "No \"{word}\" for \"{name}\". Known: {}\n",
        words.join(", ")
    )
}

fn unknown(name: &str, known: &str) -> String {
    format!("Unknown parameter \"{name}\". Known: {known}\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::pairs;

    fn read(query: &str) -> Result<Question, String> {
        Question::read(pairs(query))
    }

    #[test]
    fn a_question_is_read_word_by_word() {
        let asked = read("by=project,model&grain=day&model=a&model=b&by=model,session&agent=");
        let asked = asked.unwrap();
        assert_eq!(asked.by, [Dim::Project, Dim::Model, Dim::Session]);
        assert_eq!(asked.grain, Grain::Day);
        let only = ["a", "b"].map(|id| (Dim::Model, id.to_owned()));
        assert_eq!(asked.only, only);
        assert_eq!(read("").unwrap().grain, Grain::Whole);
        let asked = read("by=project,subfolder").unwrap();
        assert_eq!(asked.by, [Dim::Project, Dim::Folder]);
        assert_eq!(asked.by_word(Dim::Folder), "subfolder");
    }

    #[test]
    fn what_is_not_known_is_refused_with_what_is() {
        for (query, word) in [
            ("grain=week", "quarter"),
            ("by=model,place", "subfolder"),
            ("by=folder,subfolder", "not both"),
            ("subfolder=web", "folder"),
            ("since=2026-01-01", "from"),
            ("from=yesterday", "2026-12-18"),
            ("to=2026-12-18T09:00", "2026-12-18"),
        ] {
            let why = read(query).unwrap_err();
            assert!(why.contains(word), "{query}: {why}");
        }
        for query in ["windows=week", "stretch=0", "stretch=15m"] {
            let why = ReadingsQuestion::read(pairs(query)).unwrap_err();
            assert!(why.contains("window") || why.contains("seconds"), "{why}");
        }
    }

    #[test]
    fn days_are_whole_and_moments_take_the_quarter_hours_they_are_in() {
        let zone = Zone::fixed(60);
        let hours = |query: &str| {
            let span = read(query).unwrap().time.slots(&zone).unwrap()?;
            Some([span.from, span.to].map(|slot| Moment(slot.start()).to_string()))
        };
        assert_eq!(hours(""), None);
        assert_eq!(
            hours("from=2026-03-07&to=2026-03-08").unwrap(),
            ["2026-03-06T23:00:00Z", "2026-03-08T23:00:00Z"]
        );
        assert_eq!(
            hours("from=2026-03-07T10:14:59Z&to=2026-03-07T10:15:01Z").unwrap(),
            ["2026-03-07T10:00:00Z", "2026-03-07T10:30:00Z"]
        );
        assert_eq!(
            hours("from=2026-03-07T10:00:00Z&to=2026-03-07T10:15:00Z").unwrap(),
            ["2026-03-07T10:00:00Z", "2026-03-07T10:15:00Z"]
        );
        let backwards = read("from=2026-03-08&to=2026-03-07").unwrap();
        assert!(backwards.time.slots(&zone).is_err());
    }
}
