//! What the Mac app kept of Claude Code in its old store, as what this crate makes of the
//! same thing today. `core/docs/import-mac.md` has the rules.
//!
//! The app took the server's answer apart and kept one row for each limit in it. Here the
//! rows go back into the form they were in, and through the same reader as a new answer
//! ([`answer`]), so that a limit has one name whoever asked.

use std::path::Path;

use pacer_domain::{AccountId, AccountLink, LimitReading, SourceId, UtcMs, WriterId};
use serde_json::{Map, Value, json};

use super::answer::{self, Heard};
use super::plan::Plan;
use super::switcher::{self, Told};
use crate::transcript::NO_MODEL;

/// What one row says of one limit, in the app's words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limit {
    /// Its name among the server's windows, in the table that has only those.
    pub window: Option<String>,
    /// Its kind in the server's list of limits, in the other one.
    pub kind: Option<String>,
    pub percent: f64,
    pub resets: Option<UtcMs>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub surface: Option<String>,
    pub severity: Option<String>,
    pub is_active: bool,
}

/// Under which names the app's preferences have the percentages to tell somebody of, each
/// with the window that they are of.
pub const ALERTS_OF_WINDOWS: [(&str, &str); 2] = [
    ("pacer.notifications.fiveHourThresholds", "five_hour"),
    ("pacer.notifications.sevenDayThresholds", "seven_day"),
];

impl Limit {
    /// One of the server's windows, by the name that its table has.
    pub fn of_window(name: &str) -> Self {
        Self {
            window: Some(name.to_owned()),
            ..Self::default()
        }
    }

    /// The one that an alert of the app's is about: `kind|model|surface`, where the last two
    /// can be empty. `None` for another text.
    pub fn of_alert(about: &str) -> Option<Self> {
        let parts: Vec<_> = about.split('|').collect();
        let [kind, model, surface] = parts[..] else {
            return None;
        };
        let said = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        Some(Self {
            kind: Some(said(kind)?),
            model_name: said(model),
            surface: said(surface),
            ..Self::default()
        })
    }

    /// What this core calls it: [`LimitReading::identity`] of every reading of it.
    pub fn identity(&self) -> Option<String> {
        let poll = Poll {
            writer: &WriterId::new("nobody"),
            account: None,
            at: UtcMs(0),
            source: "oauth",
            limits: std::slice::from_ref(self),
        };
        poll.readings().pop().map(|reading| reading.identity())
    }
}

/// All rows of one answer: of one account, by one source, at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Poll<'a> {
    pub writer: &'a WriterId,
    /// The app's id for the account.
    pub account: Option<&'a str>,
    pub at: UtcMs,
    /// The app's word for who was asked.
    pub source: &'a str,
    pub limits: &'a [Limit],
}

impl Poll<'_> {
    pub fn readings(&self) -> Vec<LimitReading> {
        let account = self.account.and_then(account);
        let heard = Heard {
            writer: self.writer,
            account: account.as_ref(),
            at: self.at,
        };
        if let "cswap" | "switcher" = self.source {
            let told: Vec<_> = self.limits.iter().filter_map(Limit::told).collect();
            return answer::shared(&told, &heard);
        }
        let body = self.answer().to_string();
        let mut readings = answer::read(body.as_bytes(), &heard).unwrap_or_default();
        if self.source != "oauth" {
            for reading in &mut readings {
                reading.source = SourceId::new(self.source);
            }
        }
        readings
    }

    /// As the server wrote it.
    fn answer(&self) -> Value {
        let mut answer = Map::new();
        let mut list = vec![];
        for limit in self.limits {
            let resets = limit.resets.map(written);
            match (&limit.window, &limit.kind) {
                (Some(window), _) => {
                    let level = json!({"utilization": limit.percent, "resets_at": resets});
                    answer.insert(window.clone(), level);
                }
                (None, kind) => list.push(json!({
                    "kind": kind, "percent": limit.percent, "resets_at": resets,
                    "severity": limit.severity, "is_active": limit.is_active,
                    "scope": {
                        "model": {"id": limit.model_id, "display_name": limit.model_name},
                        "surface": limit.surface,
                    },
                })),
            }
        }
        answer.insert("limits".to_owned(), list.into());
        answer.into()
    }
}

impl Limit {
    /// As the switcher wrote it: windows by name, and the weeks of single models.
    fn told(&self) -> Option<Told> {
        let model = self.model_id.as_ref().or(self.model_name.as_ref());
        Some(Told {
            name: self.window.as_ref().or(model)?.clone(),
            is_model: self.window.is_none(),
            percent: self.percent,
            resets: self.resets,
        })
    }
}

/// `2026-03-01T12:00:00.123Z`
fn written(at: UtcMs) -> String {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let (day, ms) = (
        pacer_domain::Day(at.0.div_euclid(DAY)),
        at.0.rem_euclid(DAY),
    );
    let (seconds, ms) = (ms / 1000, ms % 1000);
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    format!(
        "{day}T{:02}:{:02}:{seconds:02}.{ms:03}Z",
        minutes / 60,
        minutes % 60
    )
}

/// The app's word for an account whose organization no server had named.
const NOT_KNOWN: &str = "default";

/// `None` when the app did not know whose it was.
pub fn account(id: &str) -> Option<AccountId> {
    switcher::account(id).filter(|_| id != NOT_KNOWN)
}

/// What the account switcher calls the accounts of this computer, each with the app's id for
/// it. The app took it for the name of an account that nobody had named in the app, and kept
/// no word of which of the two a name is.
pub fn names_of_the_switcher(home: &Path) -> Vec<(String, String)> {
    let folders = switcher::folders(home, None); // the two that the app looked at
    folders
        .iter()
        .flat_map(|it| switcher::aliases(it))
        .collect()
}

/// Whether the app made up the name of the account `id` itself, as nobody had given one.
pub fn is_a_made_up_name(name: &str, id: &str) -> bool {
    let end = id.len().checked_sub(4).and_then(|from| id.get(from..));
    name.is_empty()
        || name == "Primary account"
        || name.starts_with("Claude account (")
        || name.strip_prefix("Account ") == Some(end.unwrap_or(id))
}

/// The one project of the app's for what agents of Claude Desktop did, in whatever folder.
const AGENTS: &str = "Claude Desktop (agent)";

/// Whether the app knew that an agent of Claude Desktop did it, from where its transcript was.
pub fn is_of_an_agent(project: &str) -> bool {
    project == AGENTS
}

/// Writes the plan into `link`, from the two words the app kept.
pub fn tell_plan(link: &mut AccountLink, subscription: Option<String>, tier: Option<String>) {
    Plan { subscription, tier }.tell(link);
}

/// Whether Claude Code made up the answer itself and no model was asked.
pub fn is_made_up(model: &str) -> bool {
    model == NO_MODEL
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::transcript::testing::Folder;

    const AT: UtcMs = UtcMs(1_766_000_000_123);

    fn readings(source: &str, limits: &[Limit]) -> Vec<LimitReading> {
        let poll = Poll {
            writer: &WriterId::new("w1"),
            account: Some("acme"),
            at: AT,
            source,
            limits,
        };
        poll.readings()
    }

    fn window(name: &str, percent: f64) -> Limit {
        Limit {
            window: Some(name.to_owned()),
            percent,
            resets: Some(UtcMs(1_766_010_000_456)),
            ..Limit::default()
        }
    }

    fn listed(kind: &str, percent: f64) -> Limit {
        Limit {
            kind: Some(kind.to_owned()),
            ..Limit {
                window: None,
                ..window("", percent)
            }
        }
    }

    #[test]
    fn rows_become_what_the_answer_they_are_of_becomes_today() {
        let body = json!({
            "five_hour": {"utilization": 39.0, "resets_at": "2025-12-17T22:20:00.456Z"},
            "limits": [
                {"kind": "session", "percent": 39, "severity": "warning", "is_active": true,
                 "resets_at": "2025-12-17T22:20:00.456Z"},
                {"kind": "weekly_scoped", "percent": 12, "severity": "normal", "is_active": false,
                 "scope": {"model": {"id": null, "display_name": "Saga"}, "surface": null},
                 "resets_at": "2025-12-17T22:20:00.456Z"},
            ],
        });
        let heard = Heard {
            writer: &WriterId::new("w1"),
            account: Some(&AccountId::in_realm("anthropic", "acme")),
            at: AT,
        };
        let today = answer::read(body.to_string().as_bytes(), &heard).unwrap();

        let mut session = listed("session", 39.0);
        (session.severity, session.is_active) = (Some("warning".to_owned()), true);
        let mut week = listed("weekly_scoped", 12.0);
        (week.severity, week.model_name) = (Some("normal".to_owned()), Some("Saga".to_owned()));
        let kept = readings("oauth", &[week, session, window("five_hour", 39.0)]);
        let sorted = |mut all: Vec<LimitReading>| {
            all.sort_by_key(LimitReading::series);
            all
        };
        assert_eq!(today.len(), 2);
        assert_eq!(sorted(kept), sorted(today));
    }

    #[test]
    fn a_reading_says_who_was_asked() {
        let of = |source: &str| {
            let readings = readings(source, &[window("seven_day", 50.0)]);
            readings
                .into_iter()
                .map(|it| it.source.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(of("oauth"), ["usage-endpoint"]);
        assert_eq!(of("cswap"), ["claude-swap"]);
        assert_eq!(of("switcher"), ["claude-swap"]);
        assert_eq!(of("something-else"), ["something-else"]);
    }

    #[test]
    fn the_switchers_weeks_of_single_models_are_named_after_them() {
        let mut week = listed("weekly_scoped", 12.0);
        week.model_name = Some("Saga".to_owned());
        let [reading] = &readings("cswap", &[week])[..] else {
            panic!()
        };
        assert_eq!(reading.scope_of.as_deref(), Some("Saga"));
        assert_eq!(reading.window.as_str(), "weekly_scoped");
        // Nothing says of what it is.
        assert_eq!(readings("cswap", &[listed("weekly_scoped", 12.0)]), []);
    }

    #[test]
    fn an_alert_is_about_the_limit_that_its_readings_are_of() {
        let mut week = listed("weekly_scoped", 12.0);
        week.model_name = Some("Saga".to_owned());
        for (about, kept) in [
            ("weekly_scoped|Saga|", week.clone()),
            (
                "weekly_scoped|Saga|web",
                Limit {
                    surface: Some("web".to_owned()),
                    ..week
                },
            ),
            ("session||", window("five_hour", 5.0)),
        ] {
            let [reading] = &readings("oauth", &[kept])[..] else {
                panic!("{about}")
            };
            let limit = Limit::of_alert(about).unwrap();
            assert_eq!(limit.identity(), Some(reading.identity()), "{about}");
        }
        let week = Limit::of_window("seven_day").identity();
        assert_eq!(week, Limit::of_alert("weekly_all||").unwrap().identity());
        for about in ["", "||", "weekly_scoped", "weekly_scoped|Saga"] {
            assert_eq!(Limit::of_alert(about), None, "{about}");
        }
    }

    #[test]
    fn the_names_that_the_app_made_up_are_known() {
        for name in [
            "",
            "Primary account",
            "Claude account (max)",
            "Claude account (a new plan)",
            "Account 4e5f",
        ] {
            assert!(is_a_made_up_name(name, "0a1b-4e5f"), "{name}");
        }
        assert!(is_a_made_up_name("Account ab", "ab"));
        for name in ["Work", "Account 2", "Account 0a1b-4e5f", "primary account"] {
            assert!(!is_a_made_up_name(name, "0a1b-4e5f"), "{name}");
        }
    }

    #[test]
    fn what_the_switcher_calls_an_account_is_found_in_both_places() {
        let home = Folder::new();
        assert_eq!(names_of_the_switcher(home.path()), []);
        home.file(
            ".claude-swap-backup/sequence.json",
            r#"{"accounts": {
                "1": {"email": "one@acme.example", "organizationUuid": "acme", "alias": "work"},
                "2": {"organizationUuid": "globex", "organizationName": "Globex"},
                "3": {"alias": "key"}, "4": 7}}"#,
        );
        home.file(
            ".local/share/claude-swap/sequence.json",
            r#"{"accounts": {"1": {"organizationUuid": "globex", "alias": "home"}}}"#,
        );
        let name = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        let found = names_of_the_switcher(home.path());
        assert_eq!(found, [name("globex", "home"), name("acme", "work")]);
        home.file(".claude-swap-backup/sequence.json", "{");
        assert_eq!(names_of_the_switcher(home.path()).len(), 1);
    }

    #[test]
    fn who_was_not_known_to_the_app_is_not_known_here() {
        assert_eq!(account("acme").unwrap().as_str(), "anthropic/acme");
        assert_eq!(account("default"), None);
        assert_eq!(account(""), None);
    }
}
