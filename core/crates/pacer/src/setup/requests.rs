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

use super::claude::Claude;
use super::options::Options;
use super::record::Record;
use super::{Here, startup};

/// Somebody else's setting of telemetry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Other {
    pub name: String,
    /// `None` when this process's environment has it.
    pub file: Option<PathBuf>,
}

/// What the environment has of it.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    Nothing,
    Theirs(String),
    /// It is on in the session of Claude Code's that this runs in, and nothing says by whom.
    OfASession,
}

impl Other {
    /// In this shell. Claude Code has what the shell has that starts it, and its settings
    /// go before that: what somebody set up there would go quiet.
    ///
    /// Within a session it is hard to tell. Claude Code passes [`ENABLE`] on to all that it
    /// starts, an app too, and keeps every `OTEL_…` to itself. So that one alone can be Pacer's
    /// own, from before its lines were taken out: to leave telemetry alone for that would have
    /// setup do nothing until the last such session is over. It can also be the person's, from
    /// the shell that they started Claude Code in, and that would go quiet. Then it is in one
    /// of the files that set up their shells, so those are asked.
    pub fn here(here: &Here, claude: &Claude) -> Option<Self> {
        match Found::among(std::env::vars_os(), claude.tells()) {
            Found::Nothing => None,
            Found::Theirs(name) => Some(Self { name, file: None }),
            Found::OfASession => {
                let zdotdir = std::env::var_os("ZDOTDIR").map(PathBuf::from);
                let found = startup::telemetry(&here.places.home, zdotdir.as_deref());
                found.map(|(name, file)| Self {
                    name,
                    file: Some(file),
                })
            }
        }
    }
}

impl Found {
    fn among(all: impl Iterator<Item = (OsString, OsString)>, is_told: bool) -> Self {
        let (mut is_session, mut enabled) = (false, None);
        for (name, value) in all {
            let Ok(name) = name.into_string() else {
                continue;
            };
            match name.as_str() {
                SESSION => is_session = true,
                ENABLE => enabled = Some(value),
                _ if is_about_telemetry(&name) => return Self::Theirs(name),
                _ => {}
            }
        }
        match enabled {
            // With Pacer's in the settings it is Pacer's, as they go before the shell.
            Some(_) if is_told => Self::Nothing,
            // Pacer turns it on and never off.
            Some(value) if is_session && value == "1" => Self::OfASession,
            Some(_) => Self::Theirs(ENABLE.to_owned()),
            None => Self::Nothing,
        }
    }
}

/// In everything that a session of Claude Code's starts, and nowhere else.
const SESSION: &str = "CLAUDECODE";

/// Why they stay uncounted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Not {
    /// The person said so.
    Declined,
    /// This Claude Code does not say which request it was, so none could be counted.
    Old,
    /// Telemetry is somebody else's already.
    Other(Other),
    /// Nobody would listen.
    NoService { are_asked_for: bool },
}

/// What is to be so in every settings file where nothing speaks against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requests {
    /// As it is there: it cannot be known from here whether it is right.
    AsIs,
    /// Not told, and what is there of it goes.
    Off(Not),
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
        return Ok(Requests::Off(Not::Declined));
    }
    match listener {
        // Who asks for them by name knows that somebody listens, as the Mac app does. And what is
        // there already is put right where it has to be.
        Listener::Unknown if !is_asked && !claude.tells() => return Ok(Requests::AsIs),
        Listener::None => {
            return Ok(Requests::Off(Not::NoService {
                are_asked_for: is_asked,
            }));
        }
        Listener::Runs | Listener::Unknown => {}
    }
    if claude.is_old().is_some() {
        return Ok(Requests::Off(Not::Old));
    }
    let other = claude.telemetry.clone();
    if let Some(other) = other.or_else(|| Other::here(here, claude)) {
        return Ok(Requests::Off(Not::Other(other)));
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
        let among = |all: &[(&str, &str)], is_told| {
            let all = all.iter().map(|(name, value)| (name.into(), value.into()));
            Found::among(all, is_told)
        };
        let theirs = |name: &str| Found::Theirs(name.to_owned());
        const OTHER: &str = "OTEL_LOGS_EXPORTER";
        assert_eq!(
            among(&[("PATH", ""), ("HOTEL", "1")], false),
            Found::Nothing
        );
        assert_eq!(among(&[("PATH", ""), (ENABLE, "1")], false), theirs(ENABLE));
        assert_eq!(among(&[("PATH", ""), (ENABLE, "1")], true), Found::Nothing);
        let both = [(ENABLE, "1"), (OTHER, "otlp")];
        assert_eq!(among(&both, true), theirs(OTHER));

        let within = |more: &[(&'static str, &'static str)], is_told| {
            among(&[&[(SESSION, "1")], more].concat(), is_told)
        };
        assert_eq!(within(&[], false), Found::Nothing);
        assert_eq!(within(&[(ENABLE, "1")], false), Found::OfASession);
        assert_eq!(within(&[(ENABLE, "1")], true), Found::Nothing);
        assert_eq!(within(&[(ENABLE, "0")], false), theirs(ENABLE));
        // Somebody gave it one in this very shell.
        assert_eq!(within(&both, false), theirs(OTHER));
    }
}
