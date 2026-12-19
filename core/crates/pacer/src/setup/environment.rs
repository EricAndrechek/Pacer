//! What the service is told of the shell that setup runs in, as systemd has none of it. A
//! later setup from a shell that says nothing of a variable keeps what the service has: that
//! shell may be another terminal, a script or `cron`, and the history would be another one
//! from then on.

use std::ffi::{OsStr, OsString};

/// Those of a line are one variable in two spellings.
///
/// Everything that decides which files the daemon reads, or it would keep another history
/// than the commands do. `DO_NOT_TRACK` and the like are not here: setup turns the switches
/// off instead, which hold for the service and for every shell.
const PASSED_ON: [&[&str]; 5] = [
    &["PACER_DATA_DIR"],
    &["XDG_DATA_HOME"],
    &["XDG_CONFIG_HOME"],
    &["CLAUDE_CONFIG_DIR"],
    &["TZ"],
];

/// What the service has of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub all: Vec<(&'static str, String)>,
    /// The names of those that this shell does not have.
    pub kept: Vec<&'static str>,
}

impl Environment {
    /// Of a shell, and of the `unit` that an earlier setup wrote. A variable that is set to
    /// nothing takes it away. `Err` says in words why there can be none.
    pub fn of(
        shell: impl Fn(&str) -> Option<OsString>,
        unit: Option<&str>,
    ) -> Result<Self, String> {
        let mut found = Self::default();
        for &spellings in PASSED_ON.iter() {
            let said = spellings
                .iter()
                .filter_map(|&name| Some((name, shell(name)?)));
            let said: Vec<_> = said.collect();
            for (name, value) in &said {
                if !value.is_empty() {
                    let value = line(value).ok_or_else(|| {
                        format!("what {name} is set to cannot be written into a unit")
                    })?;
                    found.all.push((name, value));
                }
            }
            if said.is_empty() {
                for &name in spellings {
                    if let Some(value) = unit.and_then(|unit| value_in(unit, name)) {
                        found.all.push((name, value));
                        found.kept.push(name);
                    }
                }
            }
        }
        Ok(found)
    }

    /// With their values, for setup to work where the service does.
    pub fn kept(&self) -> Vec<(&'static str, String)> {
        let all = self.all.iter().filter(|(name, _)| self.kept.contains(name));
        all.cloned().collect()
    }
}

/// What can be written into a unit: text that stays on its line.
pub fn line(text: &OsStr) -> Option<String> {
    let text = text.to_str()?;
    (!text.contains(['\n', '\r'])).then(|| text.to_owned())
}

/// The lines of a unit for these.
pub fn lines(environment: &[(&str, String)]) -> String {
    let lines = environment.iter().map(|(name, value)| of(name, value));
    lines.collect()
}

fn of(name: &str, value: &str) -> String {
    format!("Environment={}\n", quoted(&format!("{name}={value}")))
}

/// What a unit that [`lines`] went into has for a variable.
pub fn value_in(unit: &str, name: &str) -> Option<String> {
    let start = format!("Environment=\"{name}=");
    let mut lines = unit.lines();
    let rest = lines.find_map(|line| line.strip_prefix(&start)?.strip_suffix('"'))?;
    let mut value = String::new();
    let mut letters = rest.chars();
    while let Some(letter) = letters.next() {
        value.push(match letter {
            '\\' | '%' => letters.next()?,
            letter => letter,
        });
    }
    // Somebody may have written there by hand, and in another way.
    (!value.is_empty() && of(name, &value).trim_end() == format!("{start}{rest}\""))
        .then_some(value)
}

/// As systemd reads a word, whatever is in it.
pub fn quoted(word: &str) -> String {
    let word = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{word}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn environment(shell: &[(&str, &str)], unit: Option<&str>) -> Environment {
        let of = |name: &str| {
            let found = shell.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| OsString::from(value))
        };
        Environment::of(of, unit).unwrap()
    }

    fn text(environment: &Environment) -> String {
        lines(&environment.all)
    }

    #[test]
    fn what_a_shell_does_not_say_is_kept_and_nothing_takes_it_away() {
        let first = environment(
            &[("TZ", "Europe/Berlin"), ("CLAUDE_CONFIG_DIR", "/acme")],
            None,
        );
        assert!(first.kept.is_empty());
        let unit = text(&first);
        let second = environment(&[], Some(&unit));
        assert_eq!(text(&second), unit);
        assert_eq!(second.kept, ["CLAUDE_CONFIG_DIR", "TZ"]);
        assert_eq!(second.kept().len(), 2);

        let third = environment(&[("TZ", ""), ("CLAUDE_CONFIG_DIR", "/globex")], Some(&unit));
        assert_eq!(text(&third), "Environment=\"CLAUDE_CONFIG_DIR=/globex\"\n");
        assert!(third.kept.is_empty());
    }

    #[test]
    fn a_value_comes_back_from_a_unit_as_it_was() {
        for value in ["/home/sam/50% \"own\"\\x", "a=b", "%%", "\\", "ü $x"] {
            let unit = format!("[Service]\n{}Restart=always\n", of("TZ", value));
            assert_eq!(value_in(&unit, "TZ").as_deref(), Some(value), "{unit}");
            assert_eq!(value_in(&unit, "T"), None);
        }
        // By somebody's hand, or cut off.
        for line in [
            "Environment=TZ=UTC",
            "Environment=\"TZ=UTC\" \"A=b\"",
            "Environment=\"TZ=%h\"",
            "Environment=\"TZ=UTC\\\"",
            "Environment=\"TZ=\"",
            "# Environment=\"TZ=UTC\"",
        ] {
            assert_eq!(value_in(line, "TZ"), None, "{line}");
        }
    }

    #[test]
    fn a_value_that_would_end_the_line_is_refused_by_its_name() {
        let shell = |name: &str| (name == "TZ").then(|| "UTC\nExecStartPre=x".into());
        let why = Environment::of(shell, None).unwrap_err();
        assert_eq!(why, "what TZ is set to cannot be written into a unit");
    }
}
