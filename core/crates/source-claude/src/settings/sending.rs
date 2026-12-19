//! The settings that make Claude Code tell Pacer of its requests as they happen: variables
//! under `env`, and the command that gives the headers.

use std::collections::BTreeMap;

use serde_json::Value;

use super::statusline::{quoted, unquoted};

/// Turns telemetry on. The only one that Claude Code passes on to the programs it starts.
pub const ENABLE: &str = "CLAUDE_CODE_ENABLE_TELEMETRY";
const ENDPOINT: &str = "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT";
/// An entry of the settings themselves and no variable. Claude Code has the shell run it at
/// the start and every 29 minutes, and sends the headers that it prints with every signal.
/// A variable would do too, with the token in it: then that went wherever the settings go,
/// and many people keep those in a repository.
pub(super) const HEADERS: &str = "otelHeadersHelper";

/// The file in Pacer's data folder that the headers are in. By its name the command is known
/// to be Pacer's, in whatever settings it turns up.
pub const HEADERS_FILE: &str = "pacer-headers.json";

/// Where a Pacer of this machine listens, and the file with the headers that it lets in.
#[derive(Clone, Copy)]
pub struct Address<'a> {
    pub port: u16,
    pub headers: &'a str,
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
fn variables(port: u16) -> [(&'static str, String); 8] {
    [
        (ENABLE, "1".to_owned()),
        ("OTEL_LOGS_EXPORTER", "otlp".to_owned()),
        // Telemetry wakes this one too, if it lies unused in somebody's shell.
        ("OTEL_METRICS_EXPORTER", "none".to_owned()),
        ("OTEL_EXPORTER_OTLP_LOGS_PROTOCOL", "http/json".to_owned()),
        (ENDPOINT, format!("http://127.0.0.1:{port}/v1/logs")),
        ("OTEL_EXPORTER_OTLP_LOGS_COMPRESSION", "none".to_owned()),
        // `claude -p` waits this long at its end for a Pacer that hangs. Its own 2 seconds
        // would be felt; one that is not there costs nothing either way.
        ("OTEL_EXPORTER_OTLP_LOGS_TIMEOUT", "250".to_owned()),
        ("OTEL_LOGS_EXPORT_INTERVAL", "1000".to_owned()),
    ]
}

/// Without the file, as on another computer that has the same settings, it says that there are
/// no headers: Claude Code complains of a command that fails.
const OR_NONE: &str = " 2>/dev/null || echo '{}'";

fn command(file: &str) -> String {
    format!("cat {}{OR_NONE}", quoted(file))
}

/// The file, if [`command`] wrote this.
fn file_of(command: &str) -> Option<String> {
    let (file, rest) = unquoted(command.strip_prefix("cat ")?)?;
    let name = file.rsplit('/').next();
    (name == Some(HEADERS_FILE) && rest == OR_NONE).then_some(file)
}

/// Whether a variable of this name says that somebody has set telemetry up, or turned it
/// off. Where there is one in the managed settings, in the person's own or in their shell,
/// Pacer adds nothing: it could send the event log to a collector that only asked for
/// metrics.
pub fn is_about_telemetry(name: &str) -> bool {
    name == ENABLE || name.starts_with("OTEL_")
}

/// What some settings have of all this.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sending {
    /// The port of this computer where Pacer is to listen, if the address is Pacer's.
    pub to: Option<u16>,
    /// One that is about telemetry and not as Pacer writes it.
    pub other: Option<String>,
    /// The variables, and [`HEADERS`] among them.
    there: BTreeMap<String, String>,
}

impl Sending {
    /// `env` and `headers` are the entries of these names.
    pub(super) fn of(env: &Value, headers: &Value) -> Self {
        let there = env.as_object().into_iter().flatten();
        let there = there.filter(|(name, _)| is_about_telemetry(name));
        let headers = (!headers.is_null()).then(|| (HEADERS.to_owned(), headers));
        let there = there.map(|(name, value)| (name.clone(), value));
        let there = there.chain(headers);
        let there = there.map(|(name, value)| {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            (name, text)
        });
        let mut found = Self {
            there: there.collect(),
            ..Self::default()
        };
        found.to = found.port().filter(|_| found.has_headers());
        let ours = found.ours();
        let mut names = found.there.keys();
        found.other = names.find(|name| !ours.contains(&name.as_str())).cloned();
        found
    }

    /// Whether telemetry is set up there, or turned off, and not by Pacer.
    pub fn is_somebody_elses(&self) -> bool {
        self.to.is_none() && self.other.is_some()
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

    /// Whether the command for the headers is one of Pacer's.
    fn has_headers(&self) -> bool {
        let command = self.there.get(HEADERS);
        command.is_some_and(|command| file_of(command).is_some())
    }

    fn has(&self, name: &str, value: &str) -> bool {
        self.there.get(name).is_some_and(|there| there == value)
    }

    /// Those that are as Pacer writes them. One that the person has changed is theirs.
    pub(super) fn ours(&self) -> Vec<&'static str> {
        let headers = self.has_headers().then_some(HEADERS);
        let Some(port) = self.port() else {
            return headers.into_iter().collect();
        };
        let all = variables(port);
        let ours = all.iter().filter(|(name, value)| self.has(name, value));
        let ours: Vec<_> = ours.map(|(name, _)| *name).chain(headers).collect();
        // Without Pacer's command, which may have had to make room for another, all of them
        // say it: nobody else writes just these.
        let is_pacers = headers.is_some() || ours.len() == all.len();
        if is_pacers { ours } else { vec![] }
    }

    /// Those to set for it all to go to `address`. Where it does already, one that the
    /// person has changed since stays.
    pub(super) fn missing(&self, address: Address<'_>) -> Vec<(&'static str, String)> {
        if self.is_somebody_elses() {
            return vec![];
        }
        let headers = (HEADERS, command(address.headers));
        let mut wanted = variables(address.port).to_vec();
        wanted.push(headers);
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

#[cfg(test)]
mod tests;
