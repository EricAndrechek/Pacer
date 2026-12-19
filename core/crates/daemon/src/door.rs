//! The ways in: a socket in the data folder, and a port of this computer for those who
//! want one.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::net::{Ipv4Addr, Shutdown, TcpListener};
use std::path::{Path, PathBuf};

use pacer_ports::Secret;

use std::time::Duration;

use crate::hall::Hush;
use crate::http::{self, Line, Request};
use crate::routes::Reply;

pub struct Door {
    listener: Listener,
    /// What a request says about where it comes from matters.
    is_open_to_all: bool,
    key: Key,
}

/// What somebody has to show who comes in.
enum Key {
    None,
    /// In `Authorization`, as the scheme `Bearer` has it.
    Bearer(Secret),
    /// In a header of its own, [`http::TOKEN`].
    Token(Secret),
}

enum Listener {
    #[cfg(unix)]
    Socket(std::os::unix::net::UnixListener),
    Port(TcpListener),
}

impl Door {
    /// The socket at `path`, which only its owner may use.
    ///
    /// [`only_one`] is held, so a socket that is there already is one that a killed
    /// daemon left.
    #[cfg(unix)]
    pub fn socket(path: &Path) -> io::Result<Self> {
        use std::os::unix::fs::PermissionsExt;

        // Under another name until it has its permissions, so that there is no moment at
        // which somebody else could use it.
        let new = path.with_extension("new");
        match std::fs::remove_file(&new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = std::os::unix::net::UnixListener::bind(&new)?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&new, path)?;
        Ok(Self {
            listener: Listener::Socket(listener),
            is_open_to_all: false,
            key: Key::None,
        })
    }

    /// `port` of this computer, which every program on it can reach, web pages in a
    /// browser included. With `token` only those that have it.
    pub fn port(port: u16, token: Option<Secret>) -> io::Result<Self> {
        Self::at(port, token.map_or(Key::None, Key::Bearer))
    }

    /// The same, for what agents send by themselves.
    pub fn for_telemetry(port: u16, token: Secret) -> io::Result<Self> {
        Self::at(port, Key::Token(token))
    }

    fn at(port: u16, key: Key) -> io::Result<Self> {
        Ok(Self {
            listener: Listener::Port(TcpListener::bind((Ipv4Addr::LOCALHOST, port))?),
            is_open_to_all: true,
            key,
        })
    }

    /// The port it has, if it is one. Not what was asked for when that was 0.
    pub fn number(&self) -> Option<u16> {
        match &self.listener {
            Listener::Port(listener) => listener.local_addr().ok().map(|address| address.port()),
            #[cfg(unix)]
            Listener::Socket(_) => None,
        }
    }

    pub(crate) fn next(&self) -> io::Result<(Box<dyn Line>, Hush)> {
        // Only the listening: they can still be told why.
        Ok(match &self.listener {
            #[cfg(unix)]
            Listener::Socket(listener) => {
                let line = listener.accept()?.0;
                let same = line.try_clone()?;
                let hush = move || drop(same.shutdown(Shutdown::Read));
                (Box::new(line), Box::new(hush))
            }
            Listener::Port(listener) => {
                let line = listener.accept()?.0;
                let same = line.try_clone()?;
                let hush = move || drop(same.shutdown(Shutdown::Read));
                (Box::new(line), Box::new(hush))
            }
        })
    }

    /// How long somebody may take to say what they want.
    pub(crate) fn wait(&self) -> Duration {
        if self.is_open_to_all {
            http::PORT_PATIENCE
        } else {
            http::PATIENCE
        }
    }

    /// Says no to what a web page asks for.
    ///
    /// Any page can send a request here. It is told nothing of the answer, unless its own
    /// name was made to mean this computer; then that name is in `Host`.
    pub(crate) fn refuse(&self, request: &Request) -> Option<Reply> {
        let is_foreign = |name: &Option<String>| name.as_deref().is_some_and(|it| !is_here(it));
        let origin = request.origin.as_ref().map(|origin| {
            let host = origin.split_once("://").map_or("", |(_, host)| host);
            host.to_owned()
        });
        let is_refused = self.is_open_to_all && (is_foreign(&request.host) || is_foreign(&origin));
        is_refused.then(|| Reply::text(403, "Forbidden\n"))
    }

    /// Whether only the owner comes through, or whom they gave the token.
    pub(crate) fn is_private(&self) -> bool {
        !self.is_open_to_all || !matches!(self.key, Key::None)
    }

    /// Says no to who does not have the token, if there is one.
    pub(crate) fn unauthorized(&self, request: &Request) -> Option<Reply> {
        let (given, token, wanted): (_, _, &[_]) = match &self.key {
            Key::None => return None,
            Key::Bearer(token) => {
                let given = request.authorization.as_deref().unwrap_or_default();
                // The scheme is not case sensitive (RFC 9110, 11.1); the token is.
                let given = match given.split_once(' ') {
                    Some((scheme, token)) if scheme.eq_ignore_ascii_case("Bearer") => token,
                    _ => "",
                };
                (given, token, &[("WWW-Authenticate", "Bearer")])
            }
            Key::Token(token) => {
                let given = request.token.as_deref().unwrap_or_default();
                (given, token, &[("WWW-Authenticate", http::TOKEN)])
            }
        };
        (!is_same(given, token.expose())).then(|| Reply {
            headers: wanted,
            ..Reply::text(401, "Unauthorized\n")
        })
    }
}

/// Whether `host`, perhaps with a port, is this computer.
fn is_here(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    };
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|here| here.eq_ignore_ascii_case(name))
}

/// Takes as long for a token that is nearly right as for any other.
fn is_same(given: &str, token: &str) -> bool {
    let differ = given
        .bytes()
        .zip(token.bytes())
        .fold(0, |sum, (a, b)| sum | (a ^ b));
    given.len() == token.len() && std::hint::black_box(differ) == 0
}

/// Held by the daemon of a data folder for as long as it runs, however it ends.
pub struct OnlyOne(#[expect(dead_code)] File);

/// `None` when another daemon runs for this folder.
///
/// Not the store's lock: that is for a moment, whenever something is written.
pub fn only_one(folder: &Path) -> io::Result<Option<OnlyOne>> {
    let path: PathBuf = folder.join("daemon.running");
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(OnlyOne(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_of_this_computer_are_here() {
        for here in [
            "127.0.0.1",
            "localhost:7223",
            "LocalHost",
            "[::1]:7223",
            "[::1]",
        ] {
            assert!(is_here(here), "{here}");
        }
        for foreign in [
            "",
            "evil.example",
            "evil.example:7223",
            "localhost.evil.example",
            "127.0.0.1.evil.example:80",
            "localhost:80@evil.example",
            "null",
        ] {
            assert!(!is_here(foreign), "{foreign}");
        }
    }

    #[test]
    fn a_web_page_is_refused_and_a_program_is_not() {
        let door = Door::port(0, None).unwrap();
        let refused = |host: Option<&str>, origin: Option<&str>| {
            let request = Request {
                host: host.map(str::to_owned),
                origin: origin.map(str::to_owned),
                ..Request::default()
            };
            door.refuse(&request).is_some()
        };
        assert!(!refused(None, None));
        assert!(!refused(Some("localhost:7223"), None));
        assert!(!refused(
            Some("localhost:7223"),
            Some("http://localhost:3000")
        ));
        assert!(refused(Some("evil.example"), None));
        assert!(refused(
            Some("localhost:7223"),
            Some("https://evil.example")
        ));
        // A page from a file, or in a sandbox.
        assert!(refused(Some("localhost:7223"), Some("null")));
    }

    #[test]
    fn a_token_has_to_be_the_whole_one() {
        let door = Door::port(0, Some(Secret::new("acme".to_owned()))).unwrap();
        let refused = |authorization: Option<&str>| {
            let request = Request {
                authorization: authorization.map(str::to_owned),
                ..Request::default()
            };
            door.unauthorized(&request).is_some()
        };
        assert!(!refused(Some("Bearer acme")));
        assert!(!refused(Some("bearer acme")));
        assert!(!refused(Some("BEARER acme")));
        for wrong in [
            "acme",
            "Bearer acm",
            "Bearer acme1",
            "Bearer ",
            "",
            "Basic acme",
        ] {
            assert!(refused(Some(wrong)), "{wrong}");
        }
        assert!(refused(None));
    }

    #[test]
    fn each_door_has_a_header_of_its_own() {
        let secret = || Secret::new("acme".to_owned());
        let request = |authorization: Option<&str>, token: Option<&str>| Request {
            authorization: authorization.map(str::to_owned),
            token: token.map(str::to_owned),
            ..Request::default()
        };
        let (api, telemetry) = (
            Door::port(0, Some(secret())).unwrap(),
            Door::for_telemetry(0, secret()).unwrap(),
        );
        let bearer = request(Some("Bearer acme"), None);
        assert!(api.unauthorized(&bearer).is_none());
        assert!(telemetry.unauthorized(&bearer).is_some());
        let token = request(None, Some("acme"));
        assert!(api.unauthorized(&token).is_some());
        assert!(telemetry.unauthorized(&token).is_none());
        // The collector of somebody's own wants the other one.
        let both = request(Some("Basic globex"), Some("acme"));
        assert!(telemetry.unauthorized(&both).is_none());
        for wrong in ["", "acm", "acme1", "Acme", "Bearer acme"] {
            let wrong = request(None, Some(wrong));
            assert!(telemetry.unauthorized(&wrong).is_some());
        }
    }
}
