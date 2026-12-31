//! The ways in: a socket in the data folder, and a port for those who want one.

use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pacer_domain::settings::ApiPort;
use pacer_ports::Secret;

use crate::hall::Hush;
use crate::http::{self, Line, Request};
use crate::routes::Reply;
use crate::token::TokenFile;

pub struct Door {
    listener: Listener,
    rules: Arc<Rules>,
}

enum Listener {
    #[cfg(unix)]
    Socket(std::os::unix::net::UnixListener),
    Port(TcpListener),
}

/// Who may come in by a door, for as long as it is open.
pub struct Rules {
    whom: Whom,
    is_closed: AtomicBool,
}

enum Whom {
    /// The socket's permissions keep everybody else out.
    Owner,
    /// Whoever gets there, and has the token if the person made one. Where they come from is
    /// not looked at: an address, a proxy or a name that somebody chose is meant to work.
    Anybody(TokenFile),
    /// What sends telemetry on this computer. It is told this token and no web page is.
    Agents(Secret),
}

/// Somebody who was let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guest {
    Owner,
    /// They have the token.
    Trusted,
    Anybody,
}

impl Door {
    /// The socket at `path`, which only its owner may use.
    ///
    /// [`only_one`] is held, so a socket that is there already is one that a killed
    /// daemon left.
    #[cfg(unix)]
    pub fn socket(path: &Path) -> io::Result<Self> {
        use std::fs::{self, DirBuilder, Permissions};
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

        // Made in a folder that only its owner may enter, and moved to its place once it has
        // its permissions: there is no moment at which somebody else could reach it, whatever
        // the umask let `bind` give it.
        let folder = path.with_extension("new");
        let new = folder.join("s");
        // What a killed daemon left: the socket in that folder, or one by the folder's name,
        // as earlier versions made it. Not more: the folder could be somebody else's.
        let _ = fs::remove_file(&new);
        let _ = fs::remove_dir(&folder);
        match fs::symlink_metadata(&folder) {
            Ok(it) if !it.is_dir() => fs::remove_file(&folder)?,
            _ => {}
        }
        DirBuilder::new().mode(0o700).create(&folder)?;
        let bound = (|| {
            let listener = std::os::unix::net::UnixListener::bind(&new)?;
            fs::set_permissions(&new, Permissions::from_mode(0o600))?;
            fs::rename(&new, path)?;
            Ok::<_, io::Error>(listener)
        })();
        let _ = fs::remove_file(&new);
        fs::remove_dir(&folder)?;
        Ok(Self::new(Listener::Socket(bound?), Whom::Owner))
    }

    /// Where `at` says, for everybody who gets there. Or why not, without the address.
    pub fn port(at: &ApiPort, token: TokenFile) -> Result<Self, String> {
        let listener = listen(&at.address, at.port)?;
        Ok(Self::new(Listener::Port(listener), Whom::Anybody(token)))
    }

    /// For what agents send by themselves.
    pub fn for_telemetry(port: u16, token: Secret) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        Ok(Self::new(Listener::Port(listener), Whom::Agents(token)))
    }

    fn new(listener: Listener, whom: Whom) -> Self {
        let rules = Arc::new(Rules {
            whom,
            is_closed: AtomicBool::new(false),
        });
        Self { listener, rules }
    }

    /// The address and the port it has, if it is one.
    pub fn at(&self) -> Option<SocketAddr> {
        match &self.listener {
            Listener::Port(listener) => listener.local_addr().ok(),
            #[cfg(unix)]
            Listener::Socket(_) => None,
        }
    }

    pub(crate) fn rules(&self) -> &Arc<Rules> {
        &self.rules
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
}

impl Rules {
    pub(crate) const SOCKET: &str = "socket";
    pub(crate) const PORT: &str = "port";
    pub(crate) const TELEMETRY: &str = "telemetry";

    /// Which door they are of, as requests are counted (`crate::counted`).
    pub(crate) fn name(&self) -> &'static str {
        match self.whom {
            Whom::Owner => Self::SOCKET,
            Whom::Anybody(_) => Self::PORT,
            Whom::Agents(_) => Self::TELEMETRY,
        }
    }

    /// Nobody comes in any more, and who listens for news is to go.
    pub(crate) fn close(&self) {
        self.is_closed.store(true, Ordering::Relaxed);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.is_closed.load(Ordering::Relaxed)
    }

    /// How long somebody may take to say what they want.
    pub(crate) fn wait(&self) -> Duration {
        match self.whom {
            Whom::Owner => http::PATIENCE,
            Whom::Anybody(_) | Whom::Agents(_) => http::PORT_PATIENCE,
        }
    }

    /// Who it is that sent `request`, or what to say to who may not come in.
    pub(crate) fn receive(&self, request: &Request) -> Result<Guest, Reply> {
        let refused = |scheme| Reply {
            headers: scheme,
            ..Reply::text(401, "Unauthorized\n")
        };
        match &self.whom {
            Whom::Owner => Ok(Guest::Owner),
            Whom::Anybody(token) => match token.read() {
                Ok(None) => Ok(Guest::Anybody),
                Ok(Some(token)) if is_same(bearer(request), token.expose()) => Ok(Guest::Trusted),
                Ok(Some(_)) => Err(refused(&[("WWW-Authenticate", "Bearer")])),
                // The log, `pacer doctor` and the setting say what is wrong with it.
                Err(_) => Err(Reply::text(503, "The token of this API cannot be read\n")),
            },
            Whom::Agents(_) if is_of_a_web_page(request) => Err(Reply::text(403, "Forbidden\n")),
            Whom::Agents(token) => {
                let given = request.token.as_deref().unwrap_or_default();
                match is_same(given, token.expose()) {
                    true => Ok(Guest::Trusted),
                    false => Err(refused(&[("WWW-Authenticate", http::TOKEN)])),
                }
            }
        }
    }
}

/// Listens there, or says why that cannot be. No sentence has the address in it: they are
/// shown where people paste them into an issue.
fn listen(address: &str, port: u16) -> Result<TcpListener, String> {
    let found = (address, port).to_socket_addrs().map_err(|error| {
        format!("The address that the API is to have cannot be found ({error}).")
    })?;
    let mut found: Vec<_> = found.collect();
    // `localhost` has two, and a program that is told 127.0.0.1 never comes to the other.
    found.sort_by_key(SocketAddr::is_ipv6);
    let mut error = io::Error::from(ErrorKind::AddrNotAvailable);
    for at in found {
        match listen_at(at) {
            Ok(listener) => return Ok(listener),
            Err(why) if why.kind() == ErrorKind::AddrNotAvailable => error = why,
            Err(why) => {
                error = why;
                break;
            }
        }
    }
    Err(match error.kind() {
        ErrorKind::AddrInUse => format!(
            "Port {port} is taken by another program.{}",
            match cfg!(target_os = "macos") && port == ApiPort::default().port {
                true => " The Mac app has it when its API is on.",
                false => "",
            }
        ),
        ErrorKind::AddrNotAvailable => {
            "The address that the API is to have is none of this computer's at the moment."
                .to_owned()
        }
        _ => format!("Port {port} cannot be used ({error})."),
    })
}

/// For a program that is there to say that it is.
const THERE: Duration = Duration::from_millis(200);

fn listen_at(at: SocketAddr) -> io::Result<TcpListener> {
    // Never to ask another computer, which can have the address by now.
    let mut any_port = at;
    any_port.set_port(0);
    TcpListener::bind(any_port)?;
    // A Mac lets one program listen at every address and another at one of them, and gives who
    // comes there to the second. So whoever comes second has to look whether there is a first.
    // (A line can come to be that has both its ends here, where the system took this very port
    // for the other end.)
    let is_there = |line: TcpStream| line.local_addr().ok() != line.peer_addr().ok();
    if TcpStream::connect_timeout(&at, THERE).is_ok_and(is_there) {
        return Err(ErrorKind::AddrInUse.into());
    }
    TcpListener::bind(at)
}

/// Whether a web page sent it. Any page can send a request to this computer. It is told
/// nothing of the answer, unless its own name was made to mean this computer; then that name is
/// in `Host`.
fn is_of_a_web_page(request: &Request) -> bool {
    let origin = request.origin.as_deref();
    let origin = origin.map(|origin| origin.split_once("://").map_or("", |(_, host)| host));
    let mut from = request.host.as_deref().into_iter().chain(origin);
    from.any(|host| !is_here(host))
}

/// What is shown in `Authorization`, as the scheme `Bearer` has it.
fn bearer(request: &Request) -> &str {
    let given = request.authorization.as_deref().unwrap_or_default();
    // The scheme is not case sensitive (RFC 9110, 11.1); the token is.
    match given.split_once(' ') {
        Some((scheme, token)) if scheme.eq_ignore_ascii_case("Bearer") => token,
        _ => "",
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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

    fn secret() -> Secret {
        Secret::new("acme".to_owned())
    }

    fn rules(whom: Whom) -> Rules {
        let is_closed = AtomicBool::new(false);
        Rules { whom, is_closed }
    }

    /// The API's, and its folder with a token in it or with none.
    struct Api(PathBuf, Rules);

    impl Api {
        fn new(test: &str, token: Option<&str>) -> Self {
            let name = format!("pacer-door-{}-{test}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let file = TokenFile::of(&folder);
            if let Some(token) = token {
                file.write(token).unwrap();
            }
            Self(folder, rules(Whom::Anybody(file)))
        }
    }

    impl Drop for Api {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn status(rules: &Rules, request: &Request) -> Option<u16> {
        rules.receive(request).err().map(|reply| reply.status)
    }

    fn from(host: Option<&str>, origin: Option<&str>) -> Request {
        Request {
            host: host.map(str::to_owned),
            origin: origin.map(str::to_owned),
            token: Some("acme".to_owned()),
            ..Request::default()
        }
    }

    #[test]
    fn telemetry_is_not_taken_from_a_web_page() {
        let here = Some("localhost:7223");
        let rules = rules(Whom::Agents(secret()));
        let refused = |host, origin| status(&rules, &from(host, origin)) == Some(403);
        assert!(!refused(None, None));
        assert!(!refused(here, None));
        assert!(!refused(here, Some("http://localhost:3000")));
        assert!(refused(Some("evil.example"), None));
        assert!(refused(here, Some("https://evil.example")));
        // A page from a file, or in a sandbox.
        assert!(refused(here, Some("null")));
    }

    /// Behind a proxy, at another name of this computer, or at an address that only some
    /// other computers have: it is the person's to say who can come.
    #[test]
    fn the_api_does_not_look_at_where_somebody_comes_from() {
        let Api(_, rules) = &Api::new("from", None);
        for (host, origin) in [
            (Some("pacer.acme.example"), None),
            (Some("100.64.0.7:7223"), Some("https://dash.acme.example")),
            (None, Some("null")),
        ] {
            let guest = rules.receive(&from(host, origin));
            assert_eq!(guest.ok(), Some(Guest::Anybody));
        }
    }

    #[test]
    fn a_token_has_to_be_the_whole_one() {
        let Api(_, rules) = &Api::new("whole", Some("acme"));
        let with = |authorization: Option<&str>| Request {
            authorization: authorization.map(str::to_owned),
            ..Request::default()
        };
        for right in ["Bearer acme", "bearer acme", "BEARER acme"] {
            let guest = rules.receive(&with(Some(right))).ok();
            assert_eq!(guest, Some(Guest::Trusted));
        }
        for wrong in [
            "acme",
            "Bearer acm",
            "Bearer acme1",
            "Bearer ",
            "",
            "Basic acme",
        ] {
            assert_eq!(status(rules, &with(Some(wrong))), Some(401), "{wrong}");
        }
        assert_eq!(status(rules, &with(None)), Some(401));
    }

    /// It was made to keep others out.
    #[test]
    fn a_token_that_cannot_be_used_lets_nobody_in() {
        let Api(_, rules) = &Api::new("unusable", Some(" "));
        assert_eq!(status(rules, &Request::default()), Some(503));
    }

    #[test]
    fn each_door_has_a_header_of_its_own() {
        let request = |authorization: Option<&str>, token: Option<&str>| Request {
            authorization: authorization.map(str::to_owned),
            token: token.map(str::to_owned),
            ..Request::default()
        };
        let Api(_, api) = &Api::new("own", Some("acme"));
        let telemetry = &rules(Whom::Agents(secret()));
        let is_in = |rules: &Rules, request: &Request| rules.receive(request).is_ok();
        let bearer = request(Some("Bearer acme"), None);
        assert!(is_in(api, &bearer) && !is_in(telemetry, &bearer));
        let token = request(None, Some("acme"));
        assert!(!is_in(api, &token) && is_in(telemetry, &token));
        // The collector of somebody's own wants the other one.
        let both = request(Some("Basic globex"), Some("acme"));
        assert!(is_in(telemetry, &both));
        for wrong in ["", "acm", "acme1", "Acme", "Bearer acme"] {
            assert!(!is_in(telemetry, &request(None, Some(wrong))));
        }
    }

    #[test]
    fn a_port_that_somebody_has_is_taken_whatever_address_they_have_it_at() {
        // A Mac can ask its person whether a program may listen at every address. So there
        // only where nobody sits.
        let may_ask = cfg!(target_os = "macos") && std::env::var_os("CI").is_none();
        for (theirs, ours) in [
            ("127.0.0.1", "127.0.0.1"),
            ("127.0.0.1", "localhost"),
            ("0.0.0.0", "127.0.0.1"),
        ] {
            if theirs == "0.0.0.0" && may_ask {
                continue;
            }
            let other = TcpListener::bind((theirs, 0)).unwrap();
            let port = other.local_addr().unwrap().port();
            let why = listen(ours, port).unwrap_err();
            let says = format!("Port {port} is taken by another program.");
            assert!(why.starts_with(&says), "{theirs} and {ours}: {why}");
            drop(other);
            listen(ours, port).unwrap();
        }
    }

    #[test]
    fn an_address_of_another_computer_is_said_to_be_none_of_ours_without_repeating_it() {
        // For examples (RFC 5737).
        let why = listen("192.0.2.1", 7223).unwrap_err();
        assert!(why.contains("none of this computer's"), "{why}");
        let why = listen("nobody.invalid", 7223).unwrap_err();
        assert!(
            why.contains("cannot be found") && !why.contains("nobody"),
            "{why}"
        );
    }

    /// Whoever was told 127.0.0.1 has to find what listens at `localhost`.
    #[test]
    fn localhost_is_the_older_address_first() {
        let listener = listen("localhost", 0).unwrap();
        assert!(listener.local_addr().unwrap().is_ipv4());
    }
}
