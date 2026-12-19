//! What a person calls their plan, from the two words a login has for it. The same
//! answers as the Mac's (`PlanLabel.swift`).

use pacer_domain::AccountLink;

use crate::provider;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// `max`, `team`.
    pub subscription: Option<String>,
    /// `default_claude_max_20x`. It says more where it is given.
    pub tier: Option<String>,
}

const SUBSCRIPTION: &str = "subscription_type";
const TIER: &str = "rate_limit_tier";
/// Of words from outside.
const LONGEST: usize = 100;

impl Plan {
    pub fn name(&self) -> Option<String> {
        let word = |word: &Option<String>| {
            let word = word.as_deref().map(|word| word.trim().to_lowercase());
            word.filter(|word| !word.is_empty())
        };
        let subscription = word(&self.subscription);
        // An organization's plan is called that whatever its members may use.
        match subscription.as_deref() {
            Some("team") => return Some("Team".to_owned()),
            Some("enterprise") => return Some("Enterprise".to_owned()),
            _ => {}
        }
        let tier = word(&self.tier).unwrap_or_default();
        let words = tier.strip_prefix("default").unwrap_or(&tier);
        let words = words.strip_prefix("_claude").unwrap_or(words);
        let mut words = words.split('_').filter(|word| !word.is_empty());
        let family = words.next().and_then(capital);
        let times = words.find_map(|word| word.strip_suffix('x'));
        match (family.as_deref(), times) {
            (Some("Max"), Some("5")) => Some("Max".to_owned()),
            (Some("Max"), Some("20")) => Some("Ultra".to_owned()),
            (Some(family), Some(times)) => Some(format!("{family} {times}×")),
            // The Mac calls a Pro plan by its tier here, which is `default_claude_ai`.
            (_, None) | (None, _) => subscription.as_deref().and_then(capital).or(family),
        }
    }

    /// Writes the name into `link`, and the words too: names change, and a plan that
    /// nobody has heard of gets one later.
    pub fn tell(&self, link: &mut AccountLink) {
        link.plan = self.name();
        for (name, word) in [(SUBSCRIPTION, &self.subscription), (TIER, &self.tier)] {
            if let Some(word) = word.as_ref().filter(|word| word.len() <= LONGEST) {
                link.extras.set(&provider(), name, word.as_str().into());
            }
        }
    }
}

fn capital(word: &str) -> Option<String> {
    let mut letters = word.chars();
    let first = letters.next()?;
    let name: String = first.to_uppercase().chain(letters).collect();
    (name.len() <= LONGEST).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_are_called_what_the_mac_calls_them() {
        let name = |subscription: &str, tier: &str| {
            let word = |word: &str| (!word.is_empty()).then(|| word.to_owned());
            let plan = Plan {
                subscription: word(subscription),
                tier: word(tier),
            };
            plan.name().unwrap_or_default()
        };
        for (subscription, tier, expected) in [
            ("max", "default_claude_max_5x", "Max"),
            ("max", "default_claude_max_20x", "Ultra"),
            ("max", "default_claude_max_40x", "Max 40×"),
            ("pro", "default_claude_ai", "Pro"),
            ("", "Default_Claude_Max_20x ", "Ultra"),
            ("pro", "", "Pro"),
            ("pro", "default_claude_pro", "Pro"),
            ("team", "default_claude_max_5x", "Team"),
            ("enterprise", "", "Enterprise"),
            ("", "default_claude_saga_3x", "Saga 3×"),
            ("", "default", ""),
            ("", "", ""),
            ("élan", "", "Élan"),
        ] {
            assert_eq!(name(subscription, tier), expected, "{subscription} {tier}");
        }
    }
}
