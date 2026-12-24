//! One provider's names for its windows stay in that provider's crate. Today's
//! app has them in 109 files, so a new kind of limit means changing all of them;
//! here a limit is data, and a name of one window anywhere else is a special
//! case being born.

use std::fs;
use std::io;
use std::path::Path;

/// Unit first, so that this file does not trip over itself.
const WORDS: [(&str, &str); 2] = [("hour", "five"), ("day", "seven")];

const HOME: &str = "crates/source-claude";

/// What today's app said, word for word, and what is answered here of the same history. The
/// crates that read it must not know the names any more than the others.
const RECORDINGS: [&str; 4] = [
    "testdata/gate",
    "testdata/api",
    "testdata/mac-store",
    "crates/pacer/tests/screens",
];

pub fn check(root: &Path) -> io::Result<Vec<String>> {
    let mut problems = Vec::new();
    look_in(root, root, &mut problems)?;
    Ok(problems)
}

fn look_in(root: &Path, folder: &Path, problems: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        // The window's workspace builds into a folder of its own.
        let built = ["target", "crates/window/target"];
        if built.contains(&name.as_str()) || name == HOME || RECORDINGS.contains(&name.as_str()) {
            continue;
        }
        if has_word(&name) {
            problems.push(format!(
                "{name}: named after one provider's window (only {HOME} may be)"
            ));
        }
        if path.is_dir() {
            look_in(root, &path, problems)?;
        } else {
            let text = String::from_utf8_lossy(&fs::read(&path)?).into_owned();
            for (index, _) in text.lines().enumerate().filter(|(_, line)| has_word(line)) {
                problems.push(format!(
                    "{name}:{}: names one provider's window (only {HOME} may)",
                    index + 1
                ));
            }
        }
    }
    Ok(())
}

/// In any case, with any separator or none between the number and the unit.
fn has_word(text: &str) -> bool {
    let plain: String = text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    WORDS
        .iter()
        .any(|(unit, number)| plain.contains(&format!("{number}{unit}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_is_found() {
        for (unit, number) in WORDS {
            let capital = format!("{}{}", unit[..1].to_uppercase(), &unit[1..]);
            for text in [
                format!("{number}_{unit}"),
                format!("{number}{capital}"),
                format!("{number} {unit}s"),
                format!("\"{number}-{unit}\"").to_uppercase(),
            ] {
                assert!(has_word(&text), "{text}");
            }
        }
        assert!(!has_word("the last 7 days, every five minutes, hourly"));
    }
}
