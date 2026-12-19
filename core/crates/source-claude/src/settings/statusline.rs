//! The step in front of the person's statusline (`crates/statusline/src/main.rs` says
//! why it is there and not around it).

/// The file name of the program, by which a line of ours is known.
const PROGRAM: &str = "pacer-statusline";

/// Programs that are named without a folder and are surely no word of the shell.
const PROGRAMS: [&str; 9] = [
    "npx", "bunx", "node", "bun", "deno", "pnpm", "python3", "python", "uvx",
];

/// The step that a line starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub program: String,
    /// Pacer's data folder.
    pub data: String,
}

impl Step {
    /// What goes in front of `command`.
    pub fn before(&self, command: &str) -> String {
        let program = quoted(&self.program);
        let step = format!("[ -x {program} ] && {program} {}", quoted(&self.data));
        match command {
            _ if command.trim().is_empty() => step,
            // One process less for the shell to keep.
            _ if is_program_and_words(command) => format!("{step}; exec "),
            _ => format!("{step}; "),
        }
    }

    /// The step at the beginning of a line, and how long that beginning is.
    pub fn of(line: &str) -> Option<(Self, usize)> {
        let rest = line.strip_prefix("[ -x ")?;
        let (program, rest) = unquoted(rest)?;
        if !program.ends_with(PROGRAM) {
            return None;
        }
        let rest = rest.strip_prefix(" ] && ")?;
        let (again, rest) = unquoted(rest)?;
        let (data, rest) = unquoted(rest.strip_prefix(' ')?)?;
        if again != program {
            return None;
        }
        // Not `exec`: without a record it may have been the person's, and it does the
        // same work with or without the step.
        let rest = rest.strip_prefix("; ").unwrap_or(rest);
        Some((Self { program, data }, line.len() - rest.len()))
    }
}

/// A command like `~/bin/line --short`: nothing that the shell would do more with than
/// split it into words.
fn is_program_and_words(command: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:@%+,=~ ".contains(c);
    let first = command.split(' ').next().unwrap_or_default();
    // With `=` in it, it could be a variable for the command that follows.
    let is_program = first.contains('/') && !first.contains('=') || PROGRAMS.contains(&first);
    is_program && command.chars().all(plain)
}

/// As the shell reads it, whatever is in it.
pub(super) fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The word that [`quoted`] wrote, and what comes after it.
pub(super) fn unquoted(text: &str) -> Option<(String, &str)> {
    let mut rest = text.strip_prefix('\'')?;
    let mut word = String::new();
    loop {
        let (part, after) = rest.split_once('\'')?;
        word.push_str(part);
        match after.strip_prefix("\\''") {
            Some(after) => {
                word.push('\'');
                rest = after;
            }
            None => return Some((word, after)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step() -> Step {
        Step {
            program: "/home/sam/own place/it's/bin/pacer-statusline".into(),
            data: "/home/sam/own place/it's".into(),
        }
    }

    #[test]
    fn the_line_is_one_of_three() {
        let start = "[ -x '/home/sam/own place/it'\\''s/bin/pacer-statusline' ] && \
                     '/home/sam/own place/it'\\''s/bin/pacer-statusline' \
                     '/home/sam/own place/it'\\''s'";
        for (command, between) in [
            ("", ""),
            ("  ", ""),
            ("/usr/bin/line", "; exec "),
            ("~/.claude/statusline.sh --short", "; exec "),
            ("npx -y some-line@latest", "; exec "),
            ("bash ~/.claude/line.sh", "; "),
            ("jq -r .model.id", "; "),
            ("input=$(cat); echo \"$input\" | jq .", "; "),
            ("STYLE=a/b /usr/bin/line", "; "),
            ("/usr/bin/line; date", "; "),
            ("/usr/bin/line > /tmp/x", "; "),
            ("'/home/sam/my line' x", "; "),
            ("$HOME/bin/line", "; "),
            ("/usr/bin/line\ndate", "; "),
            ("/usr/bin/line *", "; "),
            ("echo hi", "; "),
            ("{ date; }", "; "),
        ] {
            let before = step().before(command);
            assert_eq!(before, format!("{start}{between}"), "{command}");
            let line = format!("{before}{command}");
            let (found, length) = Step::of(&line).expect("our line");
            assert_eq!(found, step());
            let left = &line[length..];
            assert_eq!(left.strip_prefix("exec ").unwrap_or(left), command);
        }
    }

    #[test]
    fn other_lines_are_not_ours() {
        for line in [
            "",
            "/usr/bin/line",
            "[ -x '/usr/bin/line' ] && '/usr/bin/line' '/tmp'",
            "[ -x '/a/pacer-statusline' ] && '/b/pacer-statusline' '/c'; date",
            "[ -x '/a/pacer-statusline",
        ] {
            assert_eq!(Step::of(line), None, "{line}");
        }
    }
}
