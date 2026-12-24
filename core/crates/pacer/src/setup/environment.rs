//! What the service is told of the shell that setup runs in, as it has none of it. A
//! later setup from a shell that says nothing of a variable keeps what the service has: that
//! shell may be another terminal, a script or `cron`, and the history would be another one
//! from then on.

use std::ffi::{OsStr, OsString};

use super::service::{END, escaped, plain, start};

/// Those of a line are one variable in two spellings.
///
/// First everything that decides which files the daemon reads, or it would keep another history
/// than the commands do. `DO_NOT_TRACK` and the like are not here: setup turns the switches
/// off instead, which hold for the service and for every shell. Then how a server is
/// reached, or behind a company's proxy the service would get no limits, prices or updates
/// while every command typed in this shell does.
const PASSED_ON: [&[&str]; 12] = [
    &["PACER_DATA_DIR"],
    // Where the settings file is, or the service would keep another one.
    &["PACER_CONFIG_DIR"],
    &["XDG_DATA_HOME"],
    &["XDG_CONFIG_HOME"],
    &["CLAUDE_CONFIG_DIR"],
    &["TZ"],
    &["HTTPS_PROXY", "https_proxy"],
    &["HTTP_PROXY", "http_proxy"],
    &["ALL_PROXY", "all_proxy"],
    &["NO_PROXY", "no_proxy"],
    &["SSL_CERT_FILE"],
    &["SSL_CERT_DIR"],
];

/// Whether nothing that setup prints may have its value: the address of a proxy can have a
/// password in it.
fn is_private(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.ends_with("_PROXY") || name.starts_with("SSL_CERT")
}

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
                        format!("what {name} is set to cannot be written into the service's file")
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

/// What can be written into a unit: text that stays on its line, and that XML can have.
pub fn line(text: &OsStr) -> Option<String> {
    let text = text.to_str()?;
    let is_out = |letter: char| letter.is_control() && letter != '\t';
    (!text.contains(is_out)).then(|| text.to_owned())
}

/// The lines of a unit for these.
pub fn lines(environment: &[(&str, String)]) -> String {
    let lines = environment.iter().map(|(name, value)| of(name, value));
    lines.collect()
}

fn of(name: &str, value: &str) -> String {
    format!("{}{}{END}\n", start(name), escaped(value))
}

/// What a unit that [`lines`] went into has for a variable.
pub fn value_in(unit: &str, name: &str) -> Option<String> {
    let start = start(name);
    let mut lines = unit.lines();
    let rest = lines.find_map(|line| line.strip_prefix(&start)?.strip_suffix(END))?;
    let value = plain(rest)?;
    // Somebody may have written there by hand, and in another way.
    (!value.is_empty() && escaped(&value) == rest).then_some(value)
}

/// A unit for a screen, and the names of the variables whose values are not in it.
pub fn without_private(unit: &str) -> (Vec<String>, Vec<&'static str>) {
    let names = PASSED_ON.iter().copied().flatten().copied();
    let private: Vec<_> = names.filter(|name| is_private(name)).collect();
    let mut left_out = vec![];
    let lines = unit.lines().map(|line| {
        let is_of = |name: &&&str| line.starts_with(&start(name));
        match private.iter().find(is_of) {
            Some(name) => {
                left_out.push(*name);
                format!("{}...{END}", start(name))
            }
            None => line.to_owned(),
        }
    });
    (lines.collect(), left_out)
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
        assert_eq!(text(&third), of("CLAUDE_CONFIG_DIR", "/globex"));
        assert!(third.kept.is_empty());
    }

    #[test]
    fn a_value_comes_back_from_a_unit_as_it_was() {
        for value in ["/home/sam/50% \"own\"\\x", "a=b", "%%", "\\", "ü $x"] {
            let unit = format!("first\n{}last\n", of("TZ", value));
            assert_eq!(value_in(&unit, "TZ").as_deref(), Some(value), "{unit}");
            assert_eq!(value_in(&unit, "T"), None);
        }
        // By somebody's hand, or cut off.
        #[cfg(target_os = "macos")]
        let lines = [
            "  <key>TZ</key><string>UTC</string>",
            "<key>TZ</key>",
            "<key>TZ</key><string>UTC",
            "<key>TZ</key><string>a&#38;b</string>",
            "<key>TZ</key><string></string>",
        ];
        #[cfg(not(target_os = "macos"))]
        let lines = [
            "Environment=TZ=UTC",
            "Environment=\"TZ=UTC\" \"A=b\"",
            "Environment=\"TZ=%h\"",
            "Environment=\"TZ=UTC\\\"",
            "Environment=\"TZ=\"",
            "# Environment=\"TZ=UTC\"",
        ];
        for line in lines {
            assert_eq!(value_in(line, "TZ"), None, "{line}");
        }
    }

    #[test]
    fn a_value_that_would_end_the_line_is_refused_by_its_name() {
        let shell = |name: &str| (name == "TZ").then(|| "UTC\nx".into());
        let why = Environment::of(shell, None).unwrap_err();
        assert_eq!(
            why,
            "what TZ is set to cannot be written into the service's file"
        );
    }

    #[test]
    fn a_proxy_is_passed_on_in_the_spelling_it_has_and_never_shown() {
        let proxy = "http://sam:acme@proxy.example:8080";
        let shell = [("https_proxy", proxy), ("SSL_CERT_FILE", "/etc/acme.pem")];
        let first = environment(&shell, None);
        let unit = text(&first);
        assert_eq!(value_in(&unit, "https_proxy").as_deref(), Some(proxy));
        let (shown, left_out) = without_private(&unit);
        assert_eq!(left_out, ["https_proxy", "SSL_CERT_FILE"]);
        assert_eq!(format!("{}\n", shown[0]), of("https_proxy", "..."));
        assert!(!shown.concat().contains("acme"), "{shown:?}");

        // Another spelling of it is the same one, or the old address would go first.
        let other = environment(&[("HTTPS_PROXY", "http://localhost:1")], Some(&unit));
        assert_eq!(value_in(&text(&other), "https_proxy"), None);
        assert_eq!(other.kept, ["SSL_CERT_FILE"]);
        let none = environment(&[("HTTPS_PROXY", "")], Some(&unit));
        assert!(!text(&none).contains("proxy"));
    }
}
