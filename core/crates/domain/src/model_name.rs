//! A model's name as people read it: `claude-fable-5` is "Fable 5".
//!
//! The same rule as the Mac app's `PacerModelIdentity.displayName` (`pacerModelDisplayName`), so
//! that a limit of one model is called the same in every app. It is lenient on purpose: it takes
//! the modern order (`claude-opus-4-8`), the old one (`claude-3-5-sonnet`), provider prefixes,
//! date pins, `[1m]`, and its own output, and a name it cannot place is only stripped of what
//! comes before its last `/`.

const FAMILIES: [(&str, &str); 5] = [
    ("haiku", "Haiku"),
    ("sonnet", "Sonnet"),
    ("opus", "Opus"),
    ("fable", "Fable"),
    ("mythos", "Mythos"),
];

/// "Opus 4.7", "Sonnet 5", "Haiku 4.5", "Fable 5 1M" for the long-context variant.
pub fn model_display_name(raw: &str) -> String {
    let lowered = raw.to_lowercase();
    let mut context_1m = lowered.contains("[1m]") || lowered.contains("(1m)");
    let working = lowered.replace("[1m]", " ").replace("(1m)", " ");
    let tokens: Vec<&str> = working
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    let Some(at) = tokens
        .iter()
        .position(|token| FAMILIES.iter().any(|(word, _)| word == token))
    else {
        return short(raw).to_owned();
    };
    let family = FAMILIES
        .iter()
        .find(|(word, _)| *word == tokens[at])
        .map_or("", |(_, label)| *label);

    // A version number is digits, and not a date's eight.
    let is_version = |token: &str| {
        token.chars().count() != 8 && !token.is_empty() && token.chars().all(char::is_numeric)
    };
    // The run of numbers right after the family word, else the run right before it (the old
    // order). Only numbers beside the family count, so a region's `1` never leaks in.
    let mut run: Vec<&str> = Vec::new();
    for token in &tokens[at + 1..] {
        if !is_version(token) {
            break;
        }
        run.push(token);
        if run.len() == 2 {
            break;
        }
    }
    // "Opus 5.5 1M", the name's own way of saying `[1m]`: a name maps to itself.
    if tokens.get(at + 1 + run.len()) == Some(&"1m") {
        context_1m = true;
    }
    if run.is_empty() {
        for token in tokens[..at].iter().rev() {
            if !is_version(token) {
                break;
            }
            run.insert(0, token);
            if run.len() == 2 {
                break;
            }
        }
    }
    // As the Mac's reads the numbers: as integers, so `4-07` is 4.7 and `05` is 5.
    let whole = |digits: &str| {
        let digits = digits.trim_start_matches('0');
        if digits.is_empty() { "0" } else { digits }.to_owned()
    };
    let version = match run.as_slice() {
        [major, minor, ..] => Some(format!("{}.{}", whole(major), whole(minor))),
        [one] => {
            let digits: Vec<char> = one.chars().collect();
            // `opus-41`, a provider's compressed form of 4.1. A leading digit under 3 is a real
            // major (`10`).
            match digits.as_slice() {
                [first, second] if first.to_digit(10).is_some_and(|d| d >= 3) => {
                    Some(format!("{first}.{second}"))
                }
                _ => Some(whole(one)),
            }
        }
        [] => None,
    };
    let mut name = family.to_owned();
    if let Some(version) = version {
        name.push(' ');
        name.push_str(&version);
    }
    if context_1m {
        name.push_str(" 1M");
    }
    name
}

/// What comes after the last `/`.
fn short(name: &str) -> &str {
    name.rsplit_once('/').map_or(name, |(_, last)| last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_models_id_becomes_its_name() {
        for (raw, name) in [
            ("claude-fable-5", "Fable 5"),
            ("claude-opus-4-7", "Opus 4.7"),
            ("claude-opus-4-8-20260101", "Opus 4.8"),
            ("claude-3-5-sonnet-20241022", "Sonnet 3.5"),
            ("anthropic/claude-3-5-sonnet-20241022", "Sonnet 3.5"),
            ("us.anthropic.claude-haiku-4-5-20251001-v1:0", "Haiku 4.5"),
            ("claude-sonnet-5[1m]", "Sonnet 5 1M"),
            ("claude-opus-41", "Opus 4.1"),
            ("opus", "Opus"),
            ("claude-mythos-1", "Mythos 1"),
            ("claude-opus-5-5[1m]", "Opus 5.5 1M"),
            ("claude-opus-4-07", "Opus 4.7"),
            ("claude-opus-05", "Opus 5"),
        ] {
            assert_eq!(model_display_name(raw), name, "{raw}");
        }
    }

    #[test]
    fn its_own_names_stay_and_unknown_ones_lose_their_prefix() {
        assert_eq!(model_display_name("Opus 4.7"), "Opus 4.7");
        assert_eq!(model_display_name("Fable"), "Fable");
        assert_eq!(model_display_name("vendor/large-5"), "large-5");
        assert_eq!(model_display_name("Large"), "Large");
        // A region's number is not beside the family, so it is no version.
        assert_eq!(model_display_name("us-gov-east-1-claude-opus"), "Opus");
    }

    #[test]
    fn every_name_maps_to_itself() {
        let text = include_str!("../../../testdata/prices/names.json");
        let names: serde_json::Value = serde_json::from_str(text).expect("names.json");
        let mut seen = 0;
        for case in names.as_array().expect("a list") {
            for field in ["name", "model"] {
                let name = case[field].as_str().expect("a name");
                let once = model_display_name(name);
                assert_eq!(model_display_name(&once), once, "{name:?} gave {once:?}");
                seen += 1;
            }
        }
        assert!(seen > 10);
        assert_eq!(model_display_name("Opus 5.5 1M"), "Opus 5.5 1M");
    }
}
