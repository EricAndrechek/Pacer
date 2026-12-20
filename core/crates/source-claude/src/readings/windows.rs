//! The names Claude has for its windows: short in headers (`7d_opus`), in words
//! everywhere else (`seven_day_opus`). The words are the ids, as they are in what
//! transcripts say of a refusal.

use pacer_domain::{LimitScope, WindowId, WindowKind};

const HOUR_MS: i64 = 3_600_000;

/// Short, in words, length, kind.
const KNOWN: [(&str, &str, i64, WindowKind); 2] = [
    ("5h", "five_hour", 5 * HOUR_MS, WindowKind::Rolling),
    ("7d", "seven_day", 7 * 24 * HOUR_MS, WindowKind::Fixed),
];

/// What version 1 of Pacer's API calls a window it was made for, before there were
/// others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiWindow {
    pub window: &'static str,
    /// Where it is in `limits`.
    pub field: &'static str,
    pub label: &'static str,
    pub group: &'static str,
}

pub const API_WINDOWS: [ApiWindow; 2] = [
    ApiWindow {
        window: KNOWN[0].1,
        field: "fiveHour",
        label: "5-hour",
        group: "session",
    },
    ApiWindow {
        window: KNOWN[1].1,
        field: "sevenDay",
        label: "7-day",
        group: "weekly",
    },
];

/// The week that counts the use of one model, or of a few together. Claude's word for
/// it on the usage page; the headers only number them.
const SCOPED: &str = "weekly_scoped";

/// Ends the header's name of the week of the model that was asked. An answer to Fable has
/// it beside the numbered limit that it claims, with the same share and the same end.
const OF_THE_ASKED: &str = "oi";

const FAMILIES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: WindowId,
    pub label: Option<String>,
    pub length_ms: Option<i64>,
    pub kind: WindowKind,
    pub scope: LimitScope,
    pub scope_of: Option<String>,
    /// The server only numbers what it counts.
    pub is_numbered: bool,
}

impl Window {
    /// From a header, `5h` or `7d_opus`, or nothing when it names no window. `model` is
    /// the one that was asked.
    pub fn from_short(name: &str, model: Option<&str>) -> Option<Self> {
        let (base, part) = split(name, "_");
        if let Some(known) = KNOWN.iter().find(|known| known.0 == base) {
            // Short for a word that says nothing by itself: the week of the model that
            // was asked, with what it may use beyond its plan.
            let part = part.map(|part| match part {
                OF_THE_ASKED => ("overage_included", model.unwrap_or("overage_included")),
                part => (part, part),
            });
            return Some(Self::known(known, part, model));
        }
        // One never seen, whose name still says how long it is.
        let digits = base.find(|c: char| !c.is_ascii_digit())?;
        let unit = match &base[digits..] {
            "h" => HOUR_MS,
            "d" => 24 * HOUR_MS,
            _ => return None,
        };
        let length = base[..digits].parse::<i64>().ok()?.checked_mul(unit)?;
        Some(Self {
            length_ms: Some(length),
            ..Self::unknown(name)
        })
    }

    /// Whether a header's name is the one for the week of the model that was asked.
    pub fn is_of_the_asked(name: &str) -> bool {
        split(name, "_").1 == Some(OF_THE_ASKED)
    }

    /// From anywhere else. Any name is taken: a limit nobody has seen is still a limit.
    pub fn from_words(name: &str, model: Option<&str>) -> Self {
        for known in &KNOWN {
            match name.strip_prefix(known.1) {
                Some("") => return Self::known(known, None, model),
                Some(part) if part.starts_with('_') => {
                    let part = &part[1..];
                    return Self::known(known, Some((part, part)), model);
                }
                _ => {}
            }
        }
        Self::unknown(name)
    }

    /// One of the numbered ones. `model` counts towards it, if that is known.
    pub fn scoped(number: &str, model: Option<&str>) -> Self {
        Self {
            id: WindowId::new(SCOPED),
            label: model.map(str::to_owned),
            length_ms: Some(KNOWN[1].2),
            kind: WindowKind::Fixed,
            scope: LimitScope::Model,
            scope_of: Some(number.to_owned()),
            is_numbered: true,
        }
    }

    /// The same for one that is named: `of` names the model for good, `label` for people.
    pub fn of_model(of: &str, label: &str) -> Self {
        Self {
            label: Some(label.to_owned()),
            is_numbered: false,
            ..Self::scoped(of, None)
        }
    }

    /// Whether the server's word is the one for the week of one model.
    pub fn is_weekly_of_model(kind: &str) -> bool {
        kind == SCOPED
    }

    /// `part` is the rest of its name and what it is of.
    fn known(
        (short, words, length, kind): &(&str, &str, i64, WindowKind),
        part: Option<(&str, &str)>,
        model: Option<&str>,
    ) -> Self {
        let (id, scope) = match part {
            None => ((*words).to_owned(), LimitScope::Account),
            Some((word, of)) => {
                let of_model = FAMILIES.contains(&of) || model.is_some_and(|m| m.contains(of));
                let scope = if of_model {
                    LimitScope::Model
                } else {
                    LimitScope::Group
                };
                (format!("{words}_{word}"), scope)
            }
        };
        Self {
            id: WindowId::new(id),
            label: Some((*short).to_owned()),
            length_ms: Some(*length),
            kind: kind.clone(),
            scope,
            scope_of: part.map(|(_, of)| of.to_owned()),
            is_numbered: false,
        }
    }

    fn unknown(name: &str) -> Self {
        Self {
            id: WindowId::new(name),
            label: None,
            length_ms: None,
            kind: WindowKind::Unknown,
            scope: LimitScope::Account,
            scope_of: None,
            is_numbered: false,
        }
    }
}

fn split<'a>(name: &'a str, at: &str) -> (&'a str, Option<&'a str>) {
    match name.split_once(at) {
        Some((before, after)) if !after.is_empty() => (before, Some(after)),
        _ => (name, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_spellings_name_the_same_window() {
        for (short, words) in [
            ("5h", "five_hour"),
            ("7d", "seven_day"),
            ("7d_opus", "seven_day_opus"),
        ] {
            let window = Window::from_short(short, None).unwrap();
            assert_eq!(window, Window::from_words(words, None));
            assert_eq!(window.id.as_str(), words);
        }
    }

    #[test]
    fn a_part_of_a_week_is_a_models_or_a_groups() {
        let of = |name, model| {
            let window = Window::from_short(name, model).unwrap();
            (window.scope, window.scope_of.unwrap())
        };
        assert_eq!(of("7d_opus", None), (LimitScope::Model, "opus".into()));
        assert_eq!(of("7d_cowork", None), (LimitScope::Group, "cowork".into()));
        // A family nobody had heard of, met by asking one of its models.
        let saga = Some("claude-saga-6");
        assert_eq!(of("7d_saga", saga), (LimitScope::Model, "saga".into()));
        let of_the_asked = (LimitScope::Model, "claude-saga-6".into());
        assert_eq!(of("7d_oi", saga), of_the_asked);
    }

    /// A number can look like a name, and the other way round: only here it is known.
    #[test]
    fn what_is_numbered_says_so() {
        for number in ["7", "0123456789ab", "deadbeef"] {
            assert!(Window::scoped(number, None).is_numbered);
            assert!(Window::scoped(number, Some("claude-saga-6")).is_numbered);
        }
        assert!(!Window::of_model("claude-saga-6", "Saga").is_numbered);
        assert!(!Window::from_short("7d_opus", None).unwrap().is_numbered);
    }

    #[test]
    fn a_window_never_seen_is_kept_with_what_its_name_says() {
        let window = Window::from_short("30d", None).unwrap();
        assert_eq!(window.length_ms, Some(30 * 24 * HOUR_MS));
        assert_eq!(
            (window.id.as_str(), window.kind),
            ("30d", WindowKind::Unknown)
        );
        let window = Window::from_words("lunar_month", None);
        assert_eq!(
            (window.id.as_str(), window.length_ms),
            ("lunar_month", None)
        );
        for name in ["status", "5", "h", "5w", "overage", ""] {
            assert_eq!(Window::from_short(name, None), None, "{name}");
        }
    }
}
