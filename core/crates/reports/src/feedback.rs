//! What somebody says of Pacer with `pacer feedback`: the one message that has words in it
//! which are not ours. Whoever typed them meant them for us, and is told so.

use pacer_domain::UtcMs;
use serde::{Deserialize, Serialize};

use crate::scrub::scrub;
use crate::words::{Verdict, Version};

/// What Sentry takes, in characters.
const LONGEST: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    pub at: UtcMs,
    pub version: Version,
    /// What the last gate of that session said, if there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    text: String,
}

impl Feedback {
    /// `home` is the folder of whoever says it. Cleaned before it is written down anywhere,
    /// as 0.9 cleaned it: who somebody is and what opens a door goes, and the rest stays, or
    /// a report that says what was run would say nothing. `None` when that leaves nothing.
    pub fn new(
        (at, version): (UtcMs, Version),
        text: &str,
        verdict: Option<Verdict>,
        home: &str,
    ) -> Option<Self> {
        let text: String = scrub(text, home).trim().chars().take(LONGEST).collect();
        (!text.is_empty()).then_some(Self {
            at,
            version,
            verdict,
            text,
        })
    }

    /// Cleaned once more, as the file that it waited in can be changed by hand.
    pub fn text(&self, home: &str) -> String {
        scrub(&self.text, home).chars().take(LONGEST).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::a_version;

    fn said(text: &str) -> Option<Feedback> {
        let now = (UtcMs(1_798_160_523_004), a_version());
        Feedback::new(now, text, Some(Verdict::of("go")), "/home/alice")
    }

    #[test]
    fn what_was_run_stays_and_who_ran_it_goes() {
        let said = said(
            "pacer gate --cap 85 in /home/alice/acme said GO, alice@acme.example has \
             sk-ant-oat01-abcdefgh, opus at 97%",
        );
        assert_eq!(
            said.unwrap().text("/home/alice"),
            "pacer gate --cap 85 in ~/acme said GO, <email> has <redacted>, opus at 97%"
        );
    }

    #[test]
    fn it_has_an_end_and_a_beginning() {
        assert_eq!(said(" \n "), None);
        let long = said(&"ä".repeat(5_000)).unwrap();
        assert_eq!(long.text("").chars().count(), 4096);
    }

    #[test]
    fn a_file_that_was_changed_by_hand_is_cleaned_too() {
        let mut waiting = serde_json::to_value(said("x").unwrap()).unwrap();
        waiting["text"] = "see /home/alice/acme".into();
        waiting["verdict"] = "alice".into();
        let waiting: Feedback = serde_json::from_value(waiting).unwrap();
        assert_eq!(waiting.text("/home/alice"), "see ~/acme");
        assert_eq!(waiting.verdict, Some(Verdict::of("other")));
    }
}
