//! A git remote's address, reduced to what says which repository it is.
//!
//! The cases are in `core/testdata/git-remotes.json`, shared with the Swift app:
//! change a rule there first. Whatever could be part of a password makes the whole
//! address unreadable, because a wrong guess would either keep the password or
//! make two repositories one.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Where a remote is, as `host/path`, or a folder on this machine, which begins
/// with `/`. Empty when the address names no repository for certain.
///
/// The only way to make one is to parse a git address, and that drops the scheme,
/// user, password, port, query, fragment and `.git`: an access token in a remote's
/// address can never reach a fact.
///
/// One user stays, as part of the path: an ssh login whose home folder the path
/// starts in. `alice@box:app` and `bob@box:app` are two repositories, `box/~alice/app`
/// and `box/~bob/app`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct RemoteAddress(String);

impl RemoteAddress {
    /// An address that was parsed before comes out as it is.
    pub fn parse(address: &str) -> Self {
        Self(read(address.trim()).unwrap_or_default())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for RemoteAddress {
    fn from(address: String) -> Self {
        Self::parse(&address)
    }
}

impl From<RemoteAddress> for String {
    fn from(address: RemoteAddress) -> Self {
        address.0
    }
}

impl fmt::Display for RemoteAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn read(address: &str) -> Option<String> {
    if address.starts_with('/') {
        return on_this_machine(address);
    }
    match address.split_once("://") {
        Some((scheme, rest)) => read_url(scheme, rest),
        None => read_short(address),
    }
}

fn read_url(scheme: &str, rest: &str) -> Option<String> {
    let in_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) || !scheme.chars().all(in_scheme) {
        return None;
    }
    let (rest, extra) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
    // An unescaped `?` or `#` in a password cuts the address inside it.
    if extra.contains('@') {
        return None;
    }
    let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    match scheme.to_ascii_lowercase().as_str() {
        "file" if server.is_empty() || server.eq_ignore_ascii_case("localhost") => {
            on_this_machine(path)
        }
        "file" => None, // a folder on another machine
        "ssh" | "git+ssh" | "ssh+git" => over_ssh(&Server::read(server)?, path),
        _ => {
            let server = Server::read(server)?;
            // Some servers pass another's repositories on, and have its whole
            // address for a path.
            let passed_on = path.trim_start_matches('/');
            match passed_on.split_once("://") {
                Some((scheme @ ("http" | "https"), rest)) => read_url(scheme, rest),
                _ => on_server(&server.host, path),
            }
        }
    }
}

/// Git's short form for ssh, `[user@]host:path`; or `host/path`, as an address is
/// kept.
fn read_short(address: &str) -> Option<String> {
    let mut end = address.find([':', '/'])?;
    if address[..end].contains('[') {
        // `[host:port]:path`, or a host that is a number with colons in it.
        end = address.find(']')? + 1;
    }
    let (server, path) = address.split_at(end);
    // Neither form has a query. What looks like one is part of a name, or of an
    // address that lost its scheme, with a token at the end.
    if path.contains(['?', '#']) {
        return None;
    }
    let server = Server::read(server)?;
    let Some(path) = path.strip_prefix(':') else {
        // Git reads no user here, so nobody knows what one would be.
        return if path.starts_with('/') && server.user.is_empty() {
            on_server(&server.host, path)
        } else {
            None
        };
    };
    // `helper::address` is for a program of that name, and `C:/` is a disk.
    let is_disk = end == 1 && path.starts_with(['/', '\\']);
    if path.starts_with(':') || is_disk {
        return None;
    }
    over_ssh(&server, path)
}

/// The path over ssh: from the top only with a `/` in front, else from the home
/// folder of whoever logs in.
fn over_ssh(server: &Server, path: &str) -> Option<String> {
    let below_home = path
        .strip_prefix("/~/")
        .or_else(|| path.strip_prefix("~/"))
        .or_else(|| (!path.starts_with(['/', '~'])).then_some(path));
    match below_home {
        Some(path) => on_server(&server.home()?, path),
        None => on_server(&server.host, path),
    }
}

fn on_server(host: &str, path: &str) -> Option<String> {
    // After an unescaped `/` in a password, the rest of it is in the path.
    if path.contains('@') {
        return None;
    }
    put_together(host, path)
}

fn on_this_machine(path: &str) -> Option<String> {
    // `//` begins the name of another machine, and a user can stand before it.
    if path.starts_with("//") {
        return None;
    }
    put_together("", path)
}

fn put_together(place: &str, path: &str) -> Option<String> {
    let mut path = path;
    // `/srv/app/.git` is the folder git keeps inside the checkout `/srv/app`.
    loop {
        let shorter = path.trim_end_matches('/').trim_end();
        let shorter = shorter.strip_suffix(".git").unwrap_or(shorter);
        if shorter.len() == path.len() {
            break;
        }
        path = shorter;
    }
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    (!parts.is_empty()).then(|| format!("{place}/{}", parts.join("/")))
}

struct Server<'a> {
    host: String,
    user: &'a str,
}

impl<'a> Server<'a> {
    /// `[user[:password]@]host[:port]`. A host that is a number with colons of its
    /// own (IPv6) is in square brackets, and sometimes all of it is.
    fn read(text: &'a str) -> Option<Self> {
        // The last `@`: a password may hold one that is not escaped.
        let (login, host) = text.rsplit_once('@').unwrap_or(("", text));
        let user = login.trim_start_matches('[').split(':').next()?;
        let (host, port) = match host.split_once(']') {
            Some((host, port)) => (host.trim_start_matches('['), port),
            None => (host, ""),
        };
        if host.matches(':').count() > 1 {
            let in_number = |c: char| c.is_ascii_hexdigit() || ":.".contains(c);
            let host = format!("[{}]", host.to_ascii_lowercase());
            let is_number = host[1..host.len() - 1].chars().all(in_number);
            return (is_number && is_port(port)).then_some(Self { host, user });
        }
        let (host, port_inside) = host.split_at(host.find(':').unwrap_or(host.len()));
        // Not `..` and `~`, which are folders.
        let is_name = host.starts_with(char::is_alphanumeric)
            && host
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c));
        (is_name && is_port(port) && is_port(port_inside)).then(|| Self {
            host: host.to_ascii_lowercase(),
            user,
        })
    }

    /// The folder a login starts in. `None` when the user is nothing like a login:
    /// to keep it could keep a token, and to drop it could make two people's
    /// repositories one.
    fn home(&self) -> Option<String> {
        let login = self.user.to_ascii_lowercase();
        // GitHub's logins by certificate, one for all members of an organisation.
        let is_organisation = login
            .strip_prefix("org-")
            .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()));
        if login.is_empty() || login == "git" || is_organisation {
            return Some(self.host.clone()); // everyone's login on a git server
        }
        // Linux allows 32 letters, and most tokens are longer. One that is not is
        // of no use in lower case.
        let in_login = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
        let is_login = login.len() <= 32 && login.bytes().all(in_login);
        is_login.then(|| format!("{}/~{login}", self.host))
    }
}

/// Nothing, or `:` and a number. Anything else is a password cut short by a `/`.
fn is_port(text: &str) -> bool {
    let number = text.strip_prefix(':').unwrap_or(text);
    (text.is_empty() || text.starts_with(':')) && number.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::*;

    #[derive(Deserialize)]
    struct Case {
        why: String,
        address: String,
        normalized: Option<String>,
    }

    /// The Swift tests read the same file.
    #[test]
    fn the_cases_shared_with_swift() {
        let file = include_str!("../../../../testdata/git-remotes.json");
        let cases: Vec<Case> = serde_json::from_str(file).unwrap();
        assert!(cases.len() > 50);
        for case in cases {
            let parsed = RemoteAddress::parse(&case.address);
            let expected = case.normalized.unwrap_or_default();
            assert_eq!(parsed.as_str(), expected, "{}", case.why);
        }
    }

    #[test]
    fn what_the_shared_cases_do_not_say() {
        for (address, expected) in [
            (
                "https://proxy.example/https://u:secret@git.example/acme/app.git",
                "git.example/acme/app",
            ),
            (
                "https://git.example/acme/my%20app",
                "git.example/acme/my%20app",
            ),
            ("https://git.example/acme/app?token=sec@ret", ""),
            ("//user:secret@git.example/acme/app", ""),
            ("git.example/acme/app?token=secret", ""),
        ] {
            let parsed = RemoteAddress::parse(address);
            assert_eq!(parsed.as_str(), expected, "{address}");
        }
    }

    proptest! {
        /// Whatever a password holds, and whatever comes before it.
        #[test]
        fn a_password_never_stays(
            scheme in select(vec![
                "https://", "ssh://", "https://proxy.example/https://", "http:///", "//", "", "file://",
            ]),
            password in "[Q@:/?#%. ]{0,9}",
        ) {
            let address = format!("{scheme}user:{password}@git.example/acme/app?x=1");
            let kept = RemoteAddress::parse(&address).to_string();
            // Nothing is the right answer only when there is no telling where the
            // password ends, or no server to send it to.
            let can_tell = scheme.ends_with("s://") || scheme == "ssh://";
            let clear = can_tell && !password.contains(['/', '?', '#']);
            prop_assert!(kept == "git.example/acme/app" || (!clear && kept.is_empty()), "{}", kept);
        }

        /// Reading a stored address parses it again, so that must change nothing.
        #[test]
        fn a_stored_address_stays_as_it_is(
            address in "[aB@:/?#.~\\[\\] ]{0,12}|[a:/]{0,5}://[a:/.]{0,8}|a(/|:|:~)([b. ]|/|\\.git){0,6}",
        ) {
            let parsed = RemoteAddress::parse(&address);
            prop_assert_eq!(RemoteAddress::parse(parsed.as_str()), parsed);
        }
    }
}
