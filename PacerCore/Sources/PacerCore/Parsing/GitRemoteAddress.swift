import Foundation

/// A git remote's address, reduced to what says which repository it is:
/// `git@git.example.com:acme/api.git` and
/// `https://alice:token@git.example.com/acme/api` are both
/// `git.example.com/acme/api` (#681).
///
/// Every address Pacer stores, compares or shows goes through `normalized`.
/// Two reasons: a remote can hold a password or a token, which Pacer has no
/// reason to copy out of `.git/config`, and clones of one repository are
/// written in many ways.
///
/// The cases are in `core/testdata/git-remotes.json`, shared with the Rust
/// core: change a rule there first.
///
/// **What is dropped:** the scheme, the user, the password, the port, a query
/// and a fragment, `.git`, and doubled or trailing slashes. The host is
/// lower-cased; the path keeps its case, because some servers tell `Api` from
/// `api`.
///
/// **The one user that is kept** is an ssh login whose path starts in its home
/// folder: `alice@box:api.git` and `bob@box:api.git` are two repositories. They
/// become `box/~alice/api` and `box/~bob/api`, git's own way to write a home
/// folder. `git`, the login everyone shares on a git server, names no one. A
/// user in an https address can itself be a token, so it never stays.
///
/// **A local repository** (`/srv/git/api.git`, `file:///srv/git/api.git`)
/// becomes its absolute path. Clones of it on this Mac are the same project,
/// as they always were, and the leading `/` says the address means nothing
/// elsewhere, so it is never reported as a remote. A relative path depends on
/// the folder it is read from, so it is no address.
///
/// **Anything else is `nil`,** as if there were no remote. That includes every
/// shape where part of a password could be mistaken for a host or a path.
public enum GitRemoteAddress {

    /// The address, or `nil` when `raw` does not name a repository this can
    /// read safely. Normalising a normalised address returns it unchanged.
    public static func normalized(_ raw: String) -> String? {
        guard let parts = Parts.read(raw) else { return nil }
        if parts.kind == .local {
            return join("", parts.path)
        }
        // An unescaped `/` in a password leaves the rest of it in the path
        // (`https://alice:pa/ss@host/…`), so a path with an `@` is not trusted.
        guard !parts.path.contains("@") else { return nil }

        if parts.kind == .ssh, let inHome = homeRelative(parts) {
            switch homeOwner(parts.user) {
            case .shared: return join(parts.host, inHome)
            case .login(let name): return join("\(parts.host)/~\(name)", inHome)
            case .unreadable: return nil
            }
        }
        return join(parts.host, parts.path)
    }

    /// Whether `raw` has something in it that should not be kept: a user or a
    /// password in a URL, an ssh password, a query, a fragment, or a shape
    /// `normalized` refuses to read.
    ///
    /// Only for `ProjectMeta.colorSeed`, whose exact text is a project's color
    /// and so is rewritten only when it has to be.
    static func mayHoldCredentials(_ raw: String) -> Bool {
        guard let parts = Parts.read(raw), normalized(raw) != nil else { return true }
        switch parts.kind {
        case .local: return false
        case .ssh: return parts.hasPassword || parts.hasExtra
        case .other: return !parts.user.isEmpty || parts.hasPassword || parts.hasExtra
        }
    }

    // MARK: - Home folders

    private enum HomeOwner {
        /// `git`, or no user: the home folder every client of a server shares.
        case shared
        case login(String)
        /// A user that is not shaped like a login. Dropping it could make two
        /// people's repositories one, and keeping it could keep a token.
        case unreadable
    }

    private static func homeOwner(_ user: Substring) -> HomeOwner {
        let login = user.lowercased()
        if login.isEmpty || login == "git" { return .shared }
        // GitHub's ssh-certificate logins: `org-<number>@`, for all of an
        // organisation's members.
        if login.hasPrefix("org-"), login.dropFirst(4).allSatisfy(\.isASCIIDigit) { return .shared }
        // 32 is the longest login Linux allows, shorter than most tokens; the
        // lower case makes a shorter one useless.
        let shaped = login.count <= 32 && login.allSatisfy {
            $0.isASCIILetter || $0.isASCIIDigit || "._-".contains($0)
        }
        return shaped ? .login(login) : .unreadable
    }

    /// The path below the login's home folder, or `nil` when it does not start
    /// there. `host:api.git` does; `host:/srv/api.git` and
    /// `ssh://host/srv/api.git` do not; `~` says so in either form.
    private static func homeRelative(_ parts: Parts) -> Substring? {
        if parts.path.hasPrefix("/~/") { return parts.path.dropFirst(3) }
        if parts.path.hasPrefix("~/") { return parts.path.dropFirst(2) }
        return parts.path.hasPrefix("/") || parts.path.hasPrefix("~") ? nil : parts.path
    }

    // MARK: - Putting it together

    private static func join(_ host: String, _ path: Substring) -> String? {
        var segments = path.split(separator: "/").map(String.init)
        while let last = segments.last, last.hasSuffix(".git") {
            segments.removeLast()
            // `/srv/api/.git` is the checkout's own folder: nothing is left of it.
            if last.count > 4 { segments.append(String(last.dropLast(4))) }
        }
        return segments.isEmpty ? nil : host + "/" + segments.joined(separator: "/")
    }

    // MARK: - Reading an address

    private struct Parts {
        enum Kind { case local, ssh, other }

        var kind: Kind
        /// Everything after the host, its first `/` included; for git's short
        /// ssh form, everything after the `:`.
        var path: Substring
        var host = ""
        var user: Substring = ""
        var hasPassword = false
        /// A query or a fragment.
        var hasExtra = false

        static func read(_ raw: String) -> Parts? {
            let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            // `//alice:token@host/…` is a URL without its scheme, not a folder.
            if text.hasPrefix("//") { return nil }
            if text.hasPrefix("/") { return Parts(kind: .local, path: text[...]) }
            guard let colon = text.range(of: "://") else { return readSchemeless(text) }
            return readURL(scheme: text[..<colon.lowerBound], rest: text[colon.upperBound...])
        }

        private static func readURL(scheme: Substring, rest: Substring) -> Parts? {
            guard scheme.first?.isASCIILetter == true, scheme.allSatisfy({
                $0.isASCIILetter || $0.isASCIIDigit || "+-.".contains($0)
            }) else { return nil }

            let end = rest.firstIndex { $0 == "?" || $0 == "#" } ?? rest.endIndex
            // An unescaped `?` or `#` in a password cuts the address inside it.
            guard !rest[end...].contains("@") else { return nil }
            let address = rest[..<end]
            let slash = address.firstIndex(of: "/") ?? address.endIndex
            let authority = address[..<slash]

            var parts = Parts(kind: .other, path: address[slash...], hasExtra: end != rest.endIndex)
            switch scheme.lowercased() {
            case "file":
                // Its path is this Mac's, unless it names another machine.
                guard authority.isEmpty || authority.lowercased() == "localhost" else { return nil }
                parts.kind = .local
                return parts
            case "ssh", "git+ssh", "ssh+git":
                parts.kind = .ssh
            default:
                break
            }
            return parts.readAuthority(authority) ? parts : nil
        }

        /// git's short ssh form, `[user@]host:path`, or an address that is
        /// already normalised, `host/path`.
        private static func readSchemeless(_ text: String) -> Parts? {
            // Git knows no query here, so what follows may be anything, a token too.
            guard !text.contains(where: { $0 == "?" || $0 == "#" }) else { return nil }
            var authority = text.prefix { $0 != ":" && $0 != "/" }
            if authority.contains("["), let close = text.firstIndex(of: "]") {
                // `user@[host:port]:path` and `[user@host:port]:path`.
                authority = text[...close]
            }
            let rest = text[authority.endIndex...]
            if rest.hasPrefix("/") {
                var parts = Parts(kind: .other, path: rest)
                // git reads no user from this form, so what one would be is unknown.
                return parts.readAuthority(authority) && parts.user.isEmpty ? parts : nil
            }
            guard rest.hasPrefix(":") else { return nil }
            let path = rest.dropFirst()
            // `helper::address`: the rest is a command, or a syntax only that
            // helper knows.
            if path.hasPrefix(":") { return nil }
            // `C:/Users/…` and `C:\Users\…`.
            if authority.count == 1, path.hasPrefix("/") || path.hasPrefix("\\") { return nil }
            var parts = Parts(kind: .ssh, path: path)
            return parts.readAuthority(authority) ? parts : nil
        }

        /// `[user[:password]@]host[:port]`, where a host with colons of its own
        /// (IPv6) is in brackets.
        private mutating func readAuthority(_ authority: Substring) -> Bool {
            var host = authority
            // The last `@`: a password may have one that is not escaped.
            if let at = authority.lastIndex(of: "@") {
                let info = authority[..<at].drop { $0 == "[" }
                user = info.prefix { $0 != ":" }
                hasPassword = info.contains(":")
                host = authority[authority.index(after: at)...]
            }
            var port: Substring = ""
            if let close = host.firstIndex(of: "]") {
                port = host[host.index(after: close)...]
                host = host[..<close].drop { $0 == "[" }
            }
            if host.filter({ $0 == ":" }).count > 1 {
                guard host.allSatisfy({ $0.isHexDigit || $0 == ":" || $0 == "." }) else { return false }
                self.host = "[\(host.lowercased())]"
            } else {
                if let colon = host.firstIndex(of: ":") {
                    port = host[colon...]
                    host = host[..<colon]
                }
                // A letter or a digit first: `..` and `~` are folders.
                guard let first = host.first, first.isLetter || first.isNumber,
                      host.allSatisfy({ $0.isLetter || $0.isNumber || "._-".contains($0) }) else { return false }
                self.host = host.lowercased()
            }
            // A password with an unescaped `/` reads as a port that is none.
            return port.isEmpty || (port.hasPrefix(":") && port.dropFirst().allSatisfy(\.isASCIIDigit))
        }
    }
}

private extension Character {
    var isASCIIDigit: Bool { isASCII && isNumber }
    var isASCIILetter: Bool { isASCII && isLetter }
}
