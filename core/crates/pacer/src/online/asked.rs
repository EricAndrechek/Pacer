//! What came of the last question about limits, for `pacer online` and `pacer doctor`. The
//! daemon's log has it too, but whoever wonders why there are no limits looks there last.

use pacer_domain::UtcMs;
use pacer_source_claude::{Last, Outcome};

/// How long ago, for a person.
pub fn ago(ms: i64) -> String {
    let minutes = ms / 60_000;
    match minutes {
        ..1 => "just now".to_owned(),
        1..120 => format!("{minutes} min ago"),
        120..2880 => format!("{} h ago", minutes / 60),
        _ => format!("{} days ago", minutes / 1440),
    }
}

/// For whoever is behind one, and nothing to do for whoever is offline.
pub const NO_SERVER: &str = "no server was reached. If this computer needs a proxy, set \
HTTPS_PROXY where you run `pacer setup`, and run that again.";

/// One or two sentences.
pub fn sentence(last: Last, now: UtcMs) -> String {
    let what = match last.outcome {
        Outcome::Answered => "Anthropic answered.",
        Outcome::NoNetwork => NO_SERVER,
        Outcome::Refused => "Anthropic did not say it. Pacer asks again later.",
        Outcome::TooOften => {
            "Anthropic was asked too often, perhaps by other programs too. Pacer waits and asks \
             again."
        }
        Outcome::SignedOut => {
            "Anthropic does not accept this login any more. Claude Code renews it when you use \
             it, or asks you to sign in."
        }
        Outcome::NotUnderstood => {
            "the answer has a form that this version of Pacer does not know. A newer one may."
        }
    };
    format!("Last asked {}: {what}", ago(now.0 - last.at.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_has_its_words_and_its_age() {
        let now = UtcMs(10 * 86_400_000);
        let said = |outcome, minutes: i64| {
            let at = UtcMs(now.0 - minutes * 60_000);
            sentence(Last { outcome, at }, now)
        };
        assert_eq!(
            said(Outcome::Answered, 3),
            "Last asked 3 min ago: Anthropic answered."
        );
        assert_eq!(
            said(Outcome::NoNetwork, 180),
            "Last asked 3 h ago: no server was reached. If this computer needs a proxy, set \
             HTTPS_PROXY where you run `pacer setup`, and run that again."
        );
        assert!(said(Outcome::SignedOut, 0).starts_with("Last asked just now: "));
        assert!(said(Outcome::TooOften, 2880).contains("2 days ago"));
        for outcome in [Outcome::Refused, Outcome::NotUnderstood] {
            assert!(said(outcome, 5).ends_with('.'));
        }
    }
}
