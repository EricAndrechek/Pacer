//! Telemetry that the files have which set up a person's shell. Only read where the environment
//! cannot say it, and never by starting the shell: that would run whatever is in them.

use std::path::{Path, PathBuf};

use pacer_source_claude::settings::is_about_telemetry;

use super::claude::read_if_file;

const ZSH: [&str; 4] = [".zshenv", ".zprofile", ".zshrc", ".zlogin"];
const OTHERS: [&str; 4] = [
    ".profile",
    ".bash_profile",
    ".bashrc",
    ".config/fish/config.fish",
];

/// The first variable of it that one of them gives a value, and the file. `zdotdir` is where zsh
/// looks for its own.
pub fn telemetry(home: &Path, zdotdir: Option<&Path>) -> Option<(String, PathBuf)> {
    let zsh = zdotdir.into_iter().chain([home]);
    let zsh = zsh.flat_map(|folder| ZSH.map(|name| folder.join(name)));
    let mut files = zsh.chain(OTHERS.map(|name| home.join(name)));
    files.find_map(|file| {
        let text = read_if_file(&file);
        let name = text.lines().find_map(given)?.to_owned();
        Some((name, file))
    })
}

/// The one that a line gives a value, be it for one command alone (`alias claude='OTEL_…=… claude'`).
/// Not one that it reads or takes away, nor one for a container (`docker run -e OTEL_…=…`).
fn given(line: &str) -> Option<&str> {
    // A quote begins what an alias runs, and words in it.
    let is_between = |letter: char| letter.is_whitespace() || ";&|({'\"".contains(letter);
    let words = line.split(is_between).filter(|word| !word.is_empty());
    let words: Vec<_> = words.take_while(|word| !word.starts_with('#')).collect();
    let is_export = |word: &&str| {
        *word == "--export"
            || word.starts_with('-') && !word.starts_with("--") && word.contains('x')
    };
    // Fish: `set -gx NAME value`.
    let is_fish = words.first() == Some(&"set") && words.iter().any(is_export);
    words.iter().enumerate().find_map(|(place, word)| {
        let is_of_a_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
        let end = word.find(|letter| !is_of_a_name(letter));
        let (name, rest) = word.split_at(end.unwrap_or(word.len()));
        let before = place.checked_sub(1).and_then(|before| words.get(before));
        let is_for_a_container = matches!(before, Some(&"-e" | &"--env"));
        let is_given = is_fish || rest.starts_with('=') && !is_for_a_container;
        (is_given && is_about_telemetry(name)).then_some(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "OTEL_LOGS_EXPORTER";

    #[test]
    fn a_line_that_gives_one_a_value_is_seen() {
        for line in [
            "export OTEL_LOGS_EXPORTER=otlp",
            "  OTEL_LOGS_EXPORTER=\"otlp\"",
            "export PATH=/usr/bin OTEL_LOGS_EXPORTER=otlp",
            "[ -f ~/.x ]&&export OTEL_LOGS_EXPORTER=otlp",
            "alias claude='OTEL_LOGS_EXPORTER=otlp claude'",
            "set -gx OTEL_LOGS_EXPORTER otlp",
            "set --global --export OTEL_LOGS_EXPORTER otlp",
        ] {
            assert_eq!(given(line), Some(NAME), "{line}");
        }
        let off = "export CLAUDE_CODE_ENABLE_TELEMETRY=0";
        assert_eq!(given(off), Some("CLAUDE_CODE_ENABLE_TELEMETRY"));
    }

    #[test]
    fn one_that_reads_it_or_is_for_something_else_is_not() {
        for line in [
            "",
            "# export OTEL_LOGS_EXPORTER=otlp",
            "export EDITOR=vi # OTEL_LOGS_EXPORTER=otlp",
            "unset OTEL_LOGS_EXPORTER",
            "echo \"$OTEL_LOGS_EXPORTER\"",
            "export MY_OTEL_THING=1",
            "export HOTEL_ROOM=1",
            "set -e OTEL_LOGS_EXPORTER",
            "set -gx EDITOR $OTEL_EDITOR",
            "alias web='docker run -e OTEL_LOGS_EXPORTER=otlp web'",
        ] {
            assert_eq!(given(line), None, "{line}");
        }
    }
}
