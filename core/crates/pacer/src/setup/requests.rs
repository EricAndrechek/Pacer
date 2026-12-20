//! Whether Claude Code tells Pacer of each request it makes, by OpenTelemetry. Only
//! together with the background service, which is who listens, and nowhere that somebody
//! has set telemetry up or turned it off already.

use std::ffi::OsString;
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pacer_daemon::{Intake, is_free};
use pacer_platform_native::files::user;
use pacer_ports::Secret;
use pacer_source_claude::settings::{Address, ENABLE, Sends, is_about_telemetry};

use super::Here;
use super::claude::Claude;
use super::options::Options;
use super::record::Record;

/// Somebody else's setting of telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    /// `None` when this shell has it.
    pub file: Option<PathBuf>,
}

impl Other {
    /// In this shell. Claude Code has what the shell has that starts it, and its settings
    /// go before that: what somebody set up there would go quiet.
    pub fn here(claude: &Claude) -> Option<Self> {
        Self::among(std::env::vars_os().map(|(name, _)| name), claude.tells())
    }

    /// With Pacer's own in the settings, Claude Code passes the one that turns telemetry on
    /// to everything that it starts, this perhaps too, and none of the others.
    fn among(names: impl Iterator<Item = OsString>, is_told: bool) -> Option<Self> {
        let mut names = names.filter_map(|name| name.into_string().ok());
        let name = names.find(|name| is_about_telemetry(name) && !(is_told && name == ENABLE))?;
        Some(Self { name, file: None })
    }
}

/// Why they stay uncounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Not {
    /// Telemetry is somebody else's already.
    Other(Other),
    /// They were asked for, and nobody would listen.
    NoService,
}

/// What is to be so in every settings file where nothing speaks against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requests {
    /// As it is there: it cannot be known from here whether it is right.
    AsIs,
    /// Not told, and what is there of it goes.
    Off(Option<Not>),
    On(Arc<Intake>, Headers),
}

/// The file with what Claude Code has to show, as its settings name it.
pub type Headers = Arc<str>;

/// The background service, as far as it matters here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listener {
    Runs,
    /// There is one that setup does not look after now.
    Unknown,
    None,
}

pub fn decide(
    here: &Here,
    options: Options,
    claude: &Claude,
    record: &Record,
    listener: Listener,
) -> io::Result<Requests> {
    let is_asked = options.background_requests == Some(true);
    if !is_asked && (record.requests_declined || options.background_requests == Some(false)) {
        return Ok(Requests::Off(None));
    }
    match listener {
        // Who asks for them by name knows that somebody listens, as the Mac app does. And what is
        // there already is put right where it has to be.
        Listener::Unknown if !is_asked && !claude.tells() => return Ok(Requests::AsIs),
        Listener::None => return Ok(Requests::Off(is_asked.then_some(Not::NoService))),
        Listener::Runs | Listener::Unknown => {}
    }
    // Such a Claude Code does not say which request it was, so none could be counted.
    if claude.is_old().is_some() {
        return Ok(Requests::Off(None));
    }
    if let Some(other) = &claude.telemetry {
        return Ok(Requests::Off(Some(Not::Other(other.clone()))));
    }
    if let Some(other) = Other::here(claude) {
        return Ok(Requests::Off(Some(Not::Other(other))));
    }
    intake(&here.data).map(|intake| Requests::On(Arc::new(intake), headers(here)))
}

/// Where Pacer listens, or is to. It keeps its port, unless another program has that now:
/// Claude Code would show it the token and what it sends.
fn intake(data: &Path) -> io::Result<Intake> {
    if let Ok(Some(kept)) = Intake::read(data)
        && (is_free(kept.port) || is_ours(data, kept.port))
    {
        return Ok(kept);
    }
    Intake::find(user(), token()?)
}

/// Whether our daemon is the one that listens there.
fn is_ours(data: &Path, port: u16) -> bool {
    let telemetry = pacer_client::any_daemon(data).and_then(|about| about.telemetry);
    telemetry.is_some_and(|telemetry| telemetry.port == port)
}

/// As hard to guess as a key, and to be known for whose it is, wherever it turns up.
fn token() -> io::Result<Secret> {
    let mut random = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let mut token = "pacer-".to_owned();
    for byte in random {
        let _ = write!(token, "{byte:02x}");
    }
    Ok(Secret::new(token))
}

impl Requests {
    pub fn sends(&self) -> Sends<'_> {
        match self {
            Self::AsIs => Sends::AsIs,
            Self::Off(_) => Sends::Nowhere,
            Self::On(intake, headers) => Sends::To(address(intake, headers)),
        }
    }
}

/// The data folder is checked to be text before anything else.
pub fn headers(here: &Here) -> Headers {
    Intake::headers(&here.data).to_string_lossy().into()
}

pub fn address<'a>(intake: &Intake, headers: &'a str) -> Address<'a> {
    Address {
        port: intake.port,
        headers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_new_each_time_and_long() {
        let (one, two) = (token().unwrap(), token().unwrap());
        assert_ne!(one.expose(), two.expose());
        assert_eq!(one.expose().len(), "pacer-".len() + 64);
    }

    #[test]
    fn a_variable_of_the_shell_is_seen_by_its_name() {
        let among = |names: &[&str], is_told| {
            Other::among(names.iter().map(OsString::from), is_told).map(|other| other.name)
        };
        assert_eq!(among(&["PATH", "HOTEL"], false), None);
        assert_eq!(among(&["PATH", ENABLE], false).as_deref(), Some(ENABLE));
        assert_eq!(among(&["PATH", ENABLE], true), None);
        let theirs = among(&[ENABLE, "OTEL_LOGS_EXPORTER"], true);
        assert_eq!(theirs.as_deref(), Some("OTEL_LOGS_EXPORTER"));
    }
}
