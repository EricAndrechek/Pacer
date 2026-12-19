//! The variables that make Claude Code tell Pacer of its requests as they happen.

use std::collections::BTreeMap;
use std::fmt;

use pacer_ports::Secret;
use serde_json::Value;

/// Turns telemetry on. The only one that Claude Code passes on to the programs it starts.
pub const ENABLE: &str = "CLAUDE_CODE_ENABLE_TELEMETRY";
const ENDPOINT: &str = "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT";
const HEADERS: &str = "OTEL_EXPORTER_OTLP_LOGS_HEADERS";
const BEARER: &str = "Authorization=Bearer ";

/// What each token that Pacer makes for this begins with. By it the variables are known to
/// be Pacer's, in whatever file they turn up.
pub const TOKEN: &str = "pacer-";

/// Where a Pacer of this machine listens, and what it lets in.
#[derive(Clone, Copy)]
pub struct Address<'a> {
    pub port: u16,
    pub token: &'a Secret,
}

/// What [`super::add`] does about them.
#[derive(Clone, Copy, Default)]
pub enum Sends<'a> {
    #[default]
    AsIs,
    /// Pacer's own are taken out.
    Nowhere,
    /// Not where somebody else's are: see [`Sending::is_somebody_elses`].
    To(Address<'a>),
}

/// Those that name logs, and not the general ones, so that a person's own metrics and traces
/// go where they went. What a general one of theirs would change for the logs is said again.
fn variables(port: u16, token: &str) -> [(&'static str, String); 9] {
    [
        (ENABLE, "1".to_owned()),
        ("OTEL_LOGS_EXPORTER", "otlp".to_owned()),
        // Telemetry wakes this one too, if it lies unused in somebody's shell.
        ("OTEL_METRICS_EXPORTER", "none".to_owned()),
        ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "http/json".to_owned()),
        (ENDPOINT, format!("http://127.0.0.1:{port}/v1/logs")),
        (HEADERS, format!("{BEARER}{token}")),
        ("OTEL_EXPORTER_OTLP_LOGS_COMPRESSION", "none".to_owned()),
        // `claude -p` waits this long at its end for a Pacer that hangs. Its own 2 seconds
        // would be felt; one that is not there costs nothing either way.
        ("OTEL_EXPORTER_OTLP_LOGS_TIMEOUT", "250".to_owned()),
        ("OTEL_LOGS_EXPORT_INTERVAL", "1000".to_owned()),
    ]
}

/// Whether a variable of this name says that somebody has set telemetry up, or turned it
/// off. Where there is one in the managed settings, in the person's own or in their shell,
/// Pacer adds nothing: it could send the event log to a collector that only asked for
/// metrics.
pub fn is_about_telemetry(name: &str) -> bool {
    name == ENABLE || name.starts_with("OTEL_")
}

/// What some settings have of all this. Their values are in no `Debug`: one is the token.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Sending {
    /// The port of this computer where Pacer is to listen, if the address is Pacer's.
    pub to: Option<u16>,
    /// One that is about telemetry and not as Pacer writes it.
    pub other: Option<String>,
    there: BTreeMap<String, String>,
}

impl fmt::Debug for Sending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("Sending");
        let shown = shown.field("to", &self.to).field("other", &self.other);
        shown.finish_non_exhaustive()
    }
}

impl Sending {
    /// `env` is the entry of that name.
    pub(super) fn of(env: &Value) -> Self {
        let there = env.as_object().into_iter().flatten();
        let there = there.filter(|(name, _)| is_about_telemetry(name));
        let there = there.map(|(name, value)| {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            (name.clone(), text)
        });
        let mut found = Self {
            there: there.collect(),
            ..Self::default()
        };
        found.to = found.port().filter(|_| found.token().is_some());
        let ours = found.ours();
        let mut names = found.there.keys();
        found.other = names.find(|name| !ours.contains(&name.as_str())).cloned();
        found
    }

    /// Whether telemetry is set up there, or turned off, and not by Pacer.
    pub fn is_somebody_elses(&self) -> bool {
        self.to.is_none() && self.other.is_some()
    }

    /// Whether others must not read the file for it.
    pub fn has_token(&self) -> bool {
        self.token().is_some()
    }

    /// Whether it is all as Pacer wants it, but for what the person has changed.
    pub fn goes_to(&self, address: Address<'_>) -> bool {
        self.to.is_some() && self.missing(address).is_empty()
    }

    fn port(&self) -> Option<u16> {
        let rest = self
            .there
            .get(ENDPOINT)?
            .strip_prefix("http://127.0.0.1:")?;
        rest.strip_suffix("/v1/logs")?.parse().ok()
    }

    fn token(&self) -> Option<&str> {
        let token = self.there.get(HEADERS)?.strip_prefix(BEARER)?;
        token.starts_with(TOKEN).then_some(token)
    }

    fn has(&self, name: &str, value: &str) -> bool {
        self.there.get(name).is_some_and(|there| there == value)
    }

    /// Those that are as Pacer writes them. One that the person has changed is theirs.
    pub(super) fn ours(&self) -> Vec<&'static str> {
        match (self.port(), self.token()) {
            (Some(port), Some(token)) => variables(port, token)
                .into_iter()
                .filter(|(name, value)| self.has(name, value))
                .map(|(name, _)| name)
                .collect(),
            // They send their logs elsewhere now, and only what is secret has to go.
            (None, Some(_)) => vec![HEADERS],
            _ => vec![],
        }
    }

    /// Those to set for it all to go to `address`. Where it does already, one that the
    /// person has changed since stays.
    pub(super) fn missing(&self, address: Address<'_>) -> Vec<(&'static str, String)> {
        if self.is_somebody_elses() {
            return vec![];
        }
        let wanted = variables(address.port, address.token.expose());
        let is_there = [ENDPOINT, HEADERS].iter().all(|name| {
            let mut wanted = wanted.iter();
            wanted.any(|(it, value)| it == name && self.has(it, value))
        });
        let missing = wanted.into_iter().filter(|(name, value)| match is_there {
            true => !self.there.contains_key(*name),
            false => !self.has(name, value),
        });
        missing.collect()
    }
}

/// One of them as a person is shown it: the token stays in the file.
pub(super) fn shown(name: &str, value: &str) -> String {
    let value = match value.strip_prefix(BEARER) {
        Some(_) => &format!("{BEARER}{TOKEN}…"),
        None => value,
    };
    format!("\"{name}\": \"{value}\"")
}

#[cfg(test)]
mod tests;
