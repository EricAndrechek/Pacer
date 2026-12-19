//! Something is wrong, and Pacer goes on. A sentence of ours and what can be counted about
//! it, once a day for each kind, however long it lasts.

use std::collections::BTreeSet;

use pacer_domain::UtcMs;
use pacer_ports::StoreError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bands;
use crate::words::{Doing, Field, Version};

/// Of names in one message.
const MOST_NAMES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    /// The store cannot be opened, or takes nothing.
    Store {
        why: StoreWhy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        doing: Option<Doing>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
    },
    /// Something was used that this version does not count, so its totals are too small.
    Uncounted {
        names: Vec<Field>,
        /// The last version of Claude Code that did so.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<Version>,
    },
    /// A catch-up has not ended for this long.
    Stuck { minutes: u64 },
    /// One took this long, with nothing much to take in.
    Slow { seconds: u64 },
    /// No update came of one.
    Update {
        step: UpdateStep,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        doing: Option<Doing>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
    },
    /// Claude Code writes something else than this version knows. Names, never a value.
    Fields { names: Vec<Field> },
    /// Lines about what was used in a form that this version does not know, and files that
    /// could not be read. A line that was cut off is an accident and nothing to tell of.
    Unreadable {
        lines: u64,
        files: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client: Option<Version>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoreWhy {
    Busy,
    NewerSchema,
    TrialSchema,
    CountedByNewer,
    RulesChanged,
    Invalid,
    Damaged,
    Full,
    ReadOnly,
    Locked,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateStep {
    Download,
    FeedNotOurs,
    FeedUnreadable,
    FeedTooNew,
    FeedOfAnotherChannel,
    FeedOlder,
    FeedExpired,
    BuildNotOurs,
    BuildDoesNotRun,
    Disk,
}

/// One that was noticed, and when and by which version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Noticed {
    pub at: UtcMs,
    pub version: Version,
    pub problem: Problem,
}

impl From<&StoreError> for Problem {
    fn from(error: &StoreError) -> Self {
        let (why, doing, code) = match error {
            StoreError::Busy(_) => (StoreWhy::Busy, None, None),
            StoreError::NewerSchema { .. } => (StoreWhy::NewerSchema, None, None),
            StoreError::TrialSchema { .. } => (StoreWhy::TrialSchema, None, None),
            StoreError::CountedByNewer => (StoreWhy::CountedByNewer, None, None),
            StoreError::RulesChanged => (StoreWhy::RulesChanged, None, None),
            StoreError::Invalid(_) => (StoreWhy::Invalid, None, None),
            StoreError::Corrupt(what) => (StoreWhy::Damaged, Doing::of(what), None),
            StoreError::Full => (StoreWhy::Full, None, None),
            StoreError::ReadOnly => (StoreWhy::ReadOnly, None, None),
            StoreError::Locked => (StoreWhy::Locked, None, None),
            StoreError::Failed { what, code } => (StoreWhy::Failed, Doing::of(what), *code),
        };
        Self::Store { why, doing, code }
    }
}

impl Problem {
    /// What names Claude Code's fields have. `None` when none of them can be said.
    pub fn fields(names: &BTreeSet<String>) -> Option<Self> {
        let names = said(names);
        (!names.is_empty()).then_some(Self::Fields { names })
    }

    /// `client` is the version of Claude Code that wrote them, if it is known.
    pub fn uncounted(names: &BTreeSet<String>, client: Option<&str>) -> Option<Self> {
        // That something is not counted is worth knowing when its name cannot be said too.
        (!names.is_empty()).then(|| Self::Uncounted {
            names: said(names),
            client: client.and_then(Version::read),
        })
    }

    pub fn unreadable(lines: u64, files: u64, client: Option<&str>) -> Option<Self> {
        let rough = |number: u64| bands::count(usize::try_from(number).unwrap_or(usize::MAX));
        (lines + files > 0).then(|| Self::Unreadable {
            lines: rough(lines),
            files: rough(files),
            client: client.and_then(Version::read),
        })
    }

    /// The kind of it, by which it is told once a day.
    pub fn key(&self) -> &'static str {
        match self {
            Self::Store { .. } => "store",
            Self::Uncounted { .. } => "uncounted",
            Self::Stuck { .. } => "stuck",
            Self::Slow { .. } => "slow",
            Self::Update { .. } => "update",
            Self::Fields { .. } => "fields",
            Self::Unreadable { .. } => "unreadable",
        }
    }

    pub fn sentence(&self) -> &'static str {
        match self {
            Self::Store { .. } => "The store cannot be used",
            Self::Uncounted { .. } => "Something that was used is not counted",
            Self::Stuck { .. } => "Taking in what is new does not end",
            Self::Slow { .. } => "Taking in what is new is slow",
            Self::Update { .. } => "An update failed",
            Self::Fields { .. } => "Claude Code writes fields this version does not know",
            Self::Unreadable { .. } => "Some lines of Claude Code's could not be read",
        }
    }

    /// The numbers and names that go with the sentence.
    pub fn details(&self) -> Map<String, Value> {
        // Of the one kind there is: `{"store":{"why":"damaged"}}`.
        let whole = serde_json::to_value(self).unwrap_or_default();
        let details = whole.get(self.key()).and_then(Value::as_object).cloned();
        details.unwrap_or_default()
    }

    /// Which of them are the same problem.
    pub fn fingerprint(&self) -> Vec<String> {
        let mut print = vec!["pacer-core".to_owned(), self.key().to_owned()];
        let parts = ["why", "step", "doing", "code", "names"];
        let details = self.details();
        let parts = parts.iter().filter_map(|part| details.get(*part));
        print.extend(parts.map(|part| match part {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }));
        print
    }
}

fn said(names: &BTreeSet<String>) -> Vec<Field> {
    let names = names.iter().filter_map(|name| Field::read(name));
    names.take(MOST_NAMES).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_problem_is_a_sentence_and_codes() {
        let problem = Problem::from(&StoreError::Failed {
            what: "opening the store",
            code: Some(14),
        });
        assert_eq!(problem.sentence(), "The store cannot be used");
        let expected = json!({ "why": "failed", "doing": "opening the store", "code": 14 });
        assert_eq!(Value::Object(problem.details()), expected);
        assert_eq!(
            problem.fingerprint(),
            ["pacer-core", "store", "failed", "opening the store", "14"]
        );
        // And is the same after it lay in a file.
        let text = serde_json::to_string(&problem).unwrap();
        assert_eq!(serde_json::from_str::<Problem>(&text).unwrap(), problem);
    }

    #[test]
    fn names_are_those_of_fields_or_are_left_out() {
        let all = names(&[
            "limits.novel_window",
            "missing requestId",
            "usage./home/alice/acme",
            "usage.alice@acme.example",
        ]);
        let problem = Problem::fields(&all).unwrap();
        let expected = json!({ "names": ["limits.novel_window", "missing requestId"] });
        assert_eq!(Value::Object(problem.details()), expected);
        let odd = names(&["usage.alice@acme.example"]);
        assert_eq!(Problem::fields(&odd), None);
        assert_eq!(
            Problem::uncounted(&odd, Some("acme's own")),
            Some(Problem::Uncounted {
                names: vec![],
                client: None
            })
        );
        assert_eq!(Problem::uncounted(&BTreeSet::new(), Some("2.1.9")), None);
    }

    #[test]
    fn every_kind_can_be_told() {
        let version = Version::read("0.1.0").unwrap();
        for problem in [
            Problem::from(&StoreError::CountedByNewer),
            Problem::uncounted(&names(&["usage.audio"]), Some("2.1.349")).unwrap(),
            Problem::Stuck { minutes: 32 },
            Problem::Slow { seconds: 64 },
            Problem::Update {
                step: UpdateStep::Download,
                doing: None,
                code: Some(404),
            },
            Problem::Fields { names: vec![] },
            Problem::unreadable(2_345, 0, None).unwrap(),
        ] {
            let noticed = Noticed {
                at: UtcMs(1),
                version: version.clone(),
                problem,
            };
            let text = serde_json::to_string(&noticed).unwrap();
            assert_eq!(serde_json::from_str::<Noticed>(&text).unwrap(), noticed);
            assert!(!noticed.problem.details().is_empty(), "{text}");
        }
    }
}
