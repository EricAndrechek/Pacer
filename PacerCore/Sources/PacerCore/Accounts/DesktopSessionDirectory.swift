import Foundation

/// Which account each of Claude Desktop's Claude Code sessions ran under, read
/// from Desktop's own session records (#244), and where Desktop's agent mode
/// keeps the transcripts Pacer would otherwise never see (#250).
///
/// Desktop runs its own Claude Code and writes the transcripts into the same
/// `~/.claude/projects` as the CLI, marked `"entrypoint":"claude-desktop"`. It
/// bills Desktop's login, which need not be the CLI's. A turn carries no
/// account (see `AccountActivation`), and both things the trail answers from
/// point at the CLI: the timestamp, and a root that is the default one. So
/// Desktop's turns were counted against whichever account the CLI was on.
///
/// Desktop records the answer. Every session it runs has a file at
///
///     <data dir>/claude-code-sessions/<user>/<org>/local_<id>.json
///
/// whose `cliSessionId` is the transcript's `sessionId`, and whose folder is
/// the organization it ran under, which is exactly `Account.id`. That is a
/// per-session record made at the time. A trail inferred from Desktop's tokens
/// would be neither: Desktop can hold tokens for more than one org, and can
/// change org.
///
/// **Agent mode (Cowork) is the same layout under another folder,** except that
/// its transcripts are not in `~/.claude/projects` at all. Each session gets a
/// sandboxed Claude Code config of its own:
///
///     <data dir>/local-agent-mode-sessions/<user>/<org>/local_<id>.json
///     <data dir>/local-agent-mode-sessions/<user>/<org>/local_<id>/.claude/projects/…
///
/// (and the long-lived "ditto" agent the same way one level down, under
/// `agent/`). Those `.claude` folders are scan roots like a pinned profile:
/// each one belongs to exactly one org, the folder it sits in, so the root a
/// turn was read from decides its account without asking the trail. Every
/// turn they hold goes to one project, `agentProjectPath`, because the `cwd`
/// they record is a sandbox (`/sessions/<random-name>`, or an `outputs` folder
/// inside this one) rather than anything the user would recognise. A record
/// can be missing (one real session had none), which is why the root decides
/// rather than the record; the transcript's own file name supplies the
/// session id so a missing record leaves no gap in `accounts` either.
///
/// Only the org folder's name and the record's first few kilobytes are read.
/// A record's session and org never change, so each file is read once. And
/// only its first few kilobytes: records run to megabytes (one MCP server
/// configuration is 1.8 MB of a real one, 51 MB across 86 of them), and
/// parsing them whole cost the first snapshot after launch most of a second.
/// Desktop writes `cliSessionId` second or third, well inside that.
///
/// **Every install, merged** (#295). People run several Desktops at once, one
/// per account, each with its own data folder (`DesktopInstall`). This reads
/// all of them, keyed by (install, session): two installs recording the same
/// session under one account is one session (its turns are deduplicated like
/// any other), and two naming different accounts for it is a conflict nobody
/// can settle, so it stays unattributed. An install whose Claude Code has its
/// own `CLAUDE_CONFIG_DIR` adds that folder's `projects/` as a root too.
///
/// **One reader per process, shared by reference** (`shared`): the scan
/// attributes turns from it and the HTTP API binds sessions to it (#211), and
/// two copies would each list the folder and could disagree. Every member is
/// safe from any thread.
///
/// **No lock is held across the disk.** A refresh copies what it carries
/// from the last one (`RecordIndex`) under `lock`, discovers installs and
/// lists and reads the folders without it, and publishes the result under
/// it again. Refreshes are serialised by `refreshing`, so no refresh can
/// publish over a newer one, and a caller that arrives while one runs and
/// only needed *a* recent read (the first load, `refreshIfDue`, a miss the
/// running refresh has since found) takes its result instead of repeating
/// it. The scan asks this about every turn it attributes. A session already
/// known costs only `lock`, so a slow listing (a large or remote home
/// folder, Settings' forced refresh) does not hold those up. A miss does
/// wait: a Desktop turn whose session has no record yet (at most once per
/// session per `missRefreshInterval`), like the first read of all, takes
/// `refreshing`, so it runs a refresh or waits out the one running. The scan
/// makes those calls on its own actor, never on main.
public final class DesktopSessionDirectory: @unchecked Sendable {
    /// The process's reader: every install `DesktopInstallDiscovery` finds
    /// (#295), which is none in a test process.
    public static let shared = DesktopSessionDirectory(
        discover: { DesktopInstallDiscovery.current() })

    /// The project every agent-mode turn is counted under. Not a path: the
    /// sandbox `cwd` those sessions record means nothing to the user, and it
    /// differs per session, so the turns would otherwise scatter across a
    /// dozen one-session "projects" named after random words.
    public static let agentProjectPath = "Claude Desktop (agent)"

    /// How long a session Desktop has no record for waits before its next
    /// turn reads the folder again. A record is written when a session starts,
    /// before its first turn, so a miss is either that race (gone on the next
    /// read) or a record Desktop has since deleted (gone for good). Either way
    /// one listing per session every few seconds is plenty, and costs a
    /// directory listing plus any new file.
    public static let missRefreshInterval: TimeInterval = 5

    /// How often a read looks for installs again. Discovery lists the
    /// running processes and a handful of folders, a millisecond or two, but
    /// a miss can ask every few seconds and an install appears rarely.
    public static let discoveryInterval: TimeInterval = 30

    /// The two folders of one data directory that hold session records.
    static let codeSessionsFolder = "claude-code-sessions"
    static let agentSessionsFolder = "local-agent-mode-sessions"

    private let discover: @Sendable () -> [DesktopInstall]
    /// Guards every field below. Held only to read them or publish a
    /// refresh, never across discovery or the disk.
    private let lock = NSLock()
    /// Serialises refreshes. The only lock held across I/O, and only a
    /// refresh, or a caller about to run one, ever takes it. Always taken
    /// before `lock`, never while holding it.
    private let refreshing = NSLock()

    // Written only by a refresh, which holds `refreshing`.
    private var installList: [DesktopInstall] = []
    private var lastDiscovery: Date?
    /// What the record files have said so far; see `RecordIndex`.
    private var records = RecordIndex()
    /// The merge of every install's records: a session whose installs agree
    /// on its account. Two installs naming different accounts for one session
    /// is not a guess Pacer can make, so that session has none.
    private var accountsBySession: [String: String] = [:]
    /// The roots Desktop adds to the scan, ready to scan, in a stable order:
    /// every agent-mode session's, and each install's own `CLAUDE_CONFIG_DIR`.
    private var rootList: [ClaudePathResolver.ResolvedRoot] = []
    /// Set once a refresh has published, so the first read waits for one.
    private var loaded = false
    /// When the last refresh started.
    private var lastRefresh: Date?

    // Also written by readers.
    /// Sessions that gained an account since `drainDiscovered`.
    private var discovered: [String: String] = [:]
    /// When each unrecorded session last caused a read.
    private var lastMissRead: [String: Date] = [:]

    /// Everything a refresh carries to the next, so that it reads each record
    /// once. A refresh works on its own copy, outside `lock`, and publishes
    /// it whole.
    fileprivate struct RecordIndex {
        /// `sessionId` → `Account.id` per install, keyed by
        /// `DesktopInstall.id`. Two installs are two directories, so a
        /// session is keyed by both.
        var recordedByInstall: [String: [String: String]] = [:]
        /// Agent-mode `.claude` roots (by `ResolvedRoot.root.path`) → the org
        /// they belong to.
        var agentRootAccounts: [String: String] = [:]
        /// Record files that yielded a session. Others are read again, since
        /// a record can be written before its `cliSessionId` is.
        var readFiles: Set<String> = []
        /// Record files that yielded no session, by modification date: read
        /// again only once they change, so one empty record does not cost a
        /// whole-file parse on every listing.
        var emptyFiles: [String: Date] = [:]
        /// Each record's newest activity (#245): its `lastActivityAt`, else
        /// its modification date, with the modification date it was read at,
        /// so a record is read again only once Desktop has rewritten it.
        var recordActivity: [String: (install: String, org: String, at: Date, modified: Date?)] = [:]
    }

    /// A reader of whatever `discover` returns, asked again at most every
    /// `discoveryInterval`.
    public init(discover: @escaping @Sendable () -> [DesktopInstall]) {
        self.discover = discover
    }

    /// A reader of exactly these installs.
    public convenience init(installs: [DesktopInstall]) {
        self.init(discover: { installs })
    }

    /// A reader of the given Desktop data directories (each the folder that
    /// holds `claude-code-sessions` and `local-agent-mode-sessions`).
    public convenience init(dataDirectories: [URL]) {
        self.init(installs: dataDirectories.map { DesktopInstall(dataDirectory: $0) })
    }

    /// The installs this reader covers, as of the last read.
    public var installs: [DesktopInstall] {
        loadIfNeeded()
        return lock.withLock { installList }
    }

    /// Every recorded session and its account, as of the last read.
    public var accounts: [String: String] {
        loadIfNeeded()
        return lock.withLock { accountsBySession }
    }

    /// The account Desktop recorded for `sessionId`, without reading anything
    /// new.
    public func recordedAccount(forSession sessionId: String?) -> String? {
        guard let sessionId else { return nil }
        loadIfNeeded()
        return lock.withLock { accountsBySession[sessionId] }
    }

    /// The account for a session Desktop's Claude Code wrote, reading any new
    /// records first when it is not known yet.
    public func accountForDesktopSession(_ sessionId: String?, now: Date = Date()) -> String? {
        guard let sessionId else { return nil }
        loadIfNeeded()
        let read = lock.withLock { () -> Bool in
            if accountsBySession[sessionId] != nil { return false }
            if let last = lastMissRead[sessionId],
               now.timeIntervalSince(last) < Self.missRefreshInterval { return false }
            lastMissRead[sessionId] = now
            return true
        }
        if read {
            refreshing.withLock {
                // A refresh that finished while this waited may have found it.
                guard lock.withLock({ accountsBySession[sessionId] }) == nil else { return }
                refreshAndPublish(now: Date(), forceDiscovery: false)
            }
        }
        return lock.withLock { accountsBySession[sessionId] }
    }

    /// The org an agent-mode root belongs to, for a turn read from it, or nil
    /// when `rootPath` is not one. Never reads the disk: the scan only reads
    /// roots this reader listed.
    public func account(forAgentRoot rootPath: String?) -> String? {
        guard let rootPath else { return nil }
        loadIfNeeded()
        return lock.withLock { records.agentRootAccounts[rootPath] }
    }

    /// Every root Desktop adds to the scan, as of the last read: each
    /// agent-mode session's `.claude` (with `agentProjectPath` as its fixed
    /// project), and each install's own `CLAUDE_CONFIG_DIR` when it has one.
    public var scanRoots: [ClaudePathResolver.ResolvedRoot] {
        loadIfNeeded()
        return lock.withLock { rootList }
    }

    /// The agent-mode folders worth watching: every session root sits under
    /// one, including those of sessions that have not started yet.
    public var agentSessionDirectories: [URL] {
        let fm = FileManager.default
        return installs
            .map { $0.dataDirectory.appendingPathComponent(Self.agentSessionsFolder) }
            .filter { Self.isDirectory($0, fm) }
    }

    /// Whether `rootPath`, a scan root's config folder as archived (#543), is
    /// an agent-mode session's sandboxed `.claude`: what `agentRoots(in:)`
    /// makes a root of, `…/local-agent-mode-sessions/…/local_<id>/.claude`.
    /// By its shape alone, so it answers for a session whose folder is gone,
    /// which is when a restore asks.
    public static func isAgentSessionRoot(_ rootPath: String) -> Bool {
        let parts = rootPath.split(separator: "/", omittingEmptySubsequences: true)
        guard parts.count >= 3, parts[parts.count - 1] == ".claude",
              parts[parts.count - 2].hasPrefix("local_") else { return false }
        return parts.dropLast(2).contains { $0 == Substring(agentSessionsFolder) }
    }

    /// Whether `path` lies under one of the agent-mode folders. No disk: the
    /// scan asks it about every hinted path that no root claims.
    public func isUnderAgentSessions(_ path: String) -> Bool {
        installs.contains {
            path.hasPrefix($0.dataDirectory.appendingPathComponent(Self.agentSessionsFolder).path + "/")
        }
    }

    /// Sessions that gained an account since the last call: what the caller
    /// re-stamps history for. On the first call that is every recorded session.
    public func drainDiscovered() -> [String: String] {
        loadIfNeeded()
        return lock.withLock {
            defer { discovered.removeAll() }
            return discovered
        }
    }

    /// Look for installs again, read every record not read before, and list
    /// the agent-mode roots again.
    public func refresh() {
        refreshing.withLock { refreshAndPublish(now: Date(), forceDiscovery: true) }
    }

    /// `refresh` without the forced discovery, at most every `interval`: what
    /// the scan cycle calls so Desktop's activity stays current (#245). A
    /// cycle runs every few seconds while anything is writing, and a record
    /// listing is a stat per record, so this bounds it.
    public func refreshIfDue(interval: TimeInterval = 30, now: Date = Date()) {
        func due() -> Bool {
            lock.withLock { lastRefresh.map { now.timeIntervalSince($0) >= interval } ?? true }
        }
        // A refresh already running set `lastRefresh` when it started, so
        // this returns at once rather than queueing behind it.
        guard due() else { return }
        refreshing.withLock {
            guard due() else { return }
            refreshAndPublish(now: now, forceDiscovery: false)
        }
    }

    /// When Desktop last ran a Claude Code or agent-mode session, per install
    /// and account: `DesktopInstall.id` → `Account.id` → the newest record's
    /// `lastActivityAt`. The evidence that a Desktop install is active on an
    /// account (#245). Desktop chat writes no record, so it is not in here.
    public var activity: [String: [String: Date]] {
        loadIfNeeded()
        let entries = lock.withLock { records.recordActivity }
        var out: [String: [String: Date]] = [:]
        for entry in entries.values
        where entry.at > (out[entry.install]?[entry.org] ?? .distantPast) {
            out[entry.install, default: [:]][entry.org] = entry.at
        }
        return out
    }

    /// The first read of anything runs the first refresh. A read that arrives
    /// while it runs waits for it, on `refreshing`, and then uses it.
    private func loadIfNeeded() {
        if lock.withLock({ loaded }) { return }
        refreshing.withLock {
            guard !lock.withLock({ loaded }) else { return }
            refreshAndPublish(now: Date(), forceDiscovery: false)
        }
    }

    /// One refresh: copy, read, publish. The caller holds `refreshing`, so
    /// nothing else writes the refresh-owned fields between the copy and the
    /// publish, and what this computes against the copy is still exact when
    /// it lands.
    private func refreshAndPublish(now: Date, forceDiscovery: Bool) {
        let (listed, carried, known, discoverNow) = lock.withLock {
            lastRefresh = now
            let due = forceDiscovery
                || (lastDiscovery.map { now.timeIntervalSince($0) >= Self.discoveryInterval } ?? true)
            if due { lastDiscovery = now }
            return (installList, records, accountsBySession, due)
        }

        // Everything that touches the disk or the process list, unlocked.
        let installs = discoverNow ? discover() : listed
        var index = carried
        let roots = index.read(installs: installs, FileManager.default)
        let (merged, gained) = Self.merge(index.recordedByInstall, over: known)

        lock.withLock {
            installList = installs
            records = index
            rootList = roots
            accountsBySession = merged
            for (session, org) in gained {
                discovered[session] = org
                lastMissRead[session] = nil
            }
            loaded = true
        }
    }

    /// Fold every install's records into one session → account map, and say
    /// which sessions gained an account (or changed it) against `known`.
    private static func merge(
        _ recordedByInstall: [String: [String: String]], over known: [String: String]
    ) -> (merged: [String: String], gained: [String: String]) {
        var orgs: [String: Set<String>] = [:]
        for records in recordedByInstall.values {
            for (session, org) in records { orgs[session, default: []].insert(org) }
        }
        var merged: [String: String] = [:]
        var gained: [String: String] = [:]
        for (session, set) in orgs {
            guard set.count == 1, let org = set.first else {
                if known[session] != nil {
                    Log.write("DesktopSessionDirectory",
                              "a session is recorded under \(set.count) accounts by different installs; leaving it unattributed")
                }
                continue
            }
            merged[session] = org
            if known[session] != org { gained[session] = org }
        }
        return (merged, gained)
    }

    /// `<root>/<user>/<org>` folders whose `<org>` is an org id. The folder
    /// *is* the account id; anything not shaped like one is some other kind
    /// of folder and says nothing. Agent mode keeps a `skills-plugin` folder
    /// at the user level whose children are org ids too, so there the user
    /// level must be an id as well.
    fileprivate static func orgFolders(
        in root: URL, _ fm: FileManager, userMustBeUUID: Bool = false
    ) -> [(String, URL)] {
        var out: [(String, URL)] = []
        for user in subdirectories(of: root, fm) {
            if userMustBeUUID, UUID(uuidString: user.lastPathComponent) == nil { continue }
            for org in subdirectories(of: user, fm) {
                let accountId = org.lastPathComponent
                guard UUID(uuidString: accountId) != nil else { continue }
                out.append((accountId, org))
            }
        }
        return out
    }

    private static func subdirectories(of url: URL, _ fm: FileManager) -> [URL] {
        let entries = (try? fm.contentsOfDirectory(
            at: url, includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles])) ?? []
        return entries.filter {
            (try? $0.resourceValues(forKeys: [.isDirectoryKey]))?.isDirectory == true
        }
    }

    fileprivate static func isDirectory(_ url: URL, _ fm: FileManager) -> Bool {
        var isDir: ObjCBool = false
        return fm.fileExists(atPath: url.path, isDirectory: &isDir) && isDir.boolValue
    }

    /// The transcript session a record describes. Nothing else in the file is
    /// kept.
    ///
    /// Looks in the first `headBytes` for the key, and takes the value only if
    /// it is a UUID, which every Claude Code session id is. Whitespace around
    /// the colon is allowed: agent mode pretty-prints its records, and its
    /// "ditto" record is 4.6 MB, so falling through to a whole-file parse for
    /// want of a space would cost exactly what reading the head is for. A
    /// record written some other way (keys reordered) is parsed whole instead.
    static func cliSessionId(in file: URL) -> String? {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        let head = (try? handle.read(upToCount: headBytes)) ?? Data()
        try? handle.close()
        if let id = stringValue(forKey: "cliSessionId", in: head), UUID(uuidString: id) != nil {
            return id
        }
        guard let data = try? Data(contentsOf: file),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let id = object["cliSessionId"] as? String, !id.isEmpty else { return nil }
        return id
    }

    /// The record's `lastActivityAt` (milliseconds since 1970), from its head.
    /// nil when it is not there, and the caller uses the modification date,
    /// which Desktop moves on every rewrite and so is never earlier.
    static func lastActivityAt(in file: URL) -> Date? {
        guard let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        let head = (try? handle.read(upToCount: headBytes)) ?? Data()
        try? handle.close()
        guard let found = head.range(of: Data(#""lastActivityAt""#.utf8)) else { return nil }
        var i = skipWhitespace(head, from: found.upperBound)
        guard i < head.endIndex, head[i] == UInt8(ascii: ":") else { return nil }
        i = skipWhitespace(head, from: head.index(after: i))
        var digits = ""
        while i < head.endIndex, (0x30...0x39).contains(head[i]) {
            digits.append(Character(UnicodeScalar(head[i])))
            i = head.index(after: i)
        }
        guard let ms = Double(digits), ms > 0 else { return nil }
        return Date(timeIntervalSince1970: ms / 1000)
    }

    /// The string value of `"key"` in a JSON fragment, without parsing it:
    /// `"key"`, optional whitespace, `:`, optional whitespace, then a quoted
    /// value with no escapes. nil for anything else, which sends the caller to
    /// a full parse.
    static func stringValue(forKey key: String, in data: Data) -> String? {
        guard let found = data.range(of: Data("\"\(key)\"".utf8)) else { return nil }
        var i = skipWhitespace(data, from: found.upperBound)
        guard i < data.endIndex, data[i] == UInt8(ascii: ":") else { return nil }
        i = skipWhitespace(data, from: data.index(after: i))
        guard i < data.endIndex, data[i] == UInt8(ascii: "\"") else { return nil }
        let start = data.index(after: i)
        guard let end = data[start...].firstIndex(of: UInt8(ascii: "\"")) else { return nil }
        return String(decoding: data[start..<end], as: UTF8.self)
    }

    private static func skipWhitespace(_ data: Data, from index: Data.Index) -> Data.Index {
        var i = index
        while i < data.endIndex, [0x20, 0x09, 0x0A, 0x0D].contains(data[i]) { i = data.index(after: i) }
        return i
    }

    /// Enough for the handful of short fields Desktop writes first.
    static let headBytes = 4096
}

extension DesktopSessionDirectory.RecordIndex {
    /// List every install's record folders, read the records not read
    /// before, and return the roots Desktop adds to the scan. All of a
    /// refresh's disk work, on the refresh's own copy, outside the lock.
    mutating func read(
        installs: [DesktopInstall], _ fm: FileManager
    ) -> [ClaudePathResolver.ResolvedRoot] {
        typealias D = DesktopSessionDirectory
        var roots: [ClaudePathResolver.ResolvedRoot] = []
        for install in installs {
            let data = install.dataDirectory
            for (org, folder) in D.orgFolders(
                in: data.appendingPathComponent(D.codeSessionsFolder), fm) {
                readRecords(in: folder, accountId: org, install: install.id, fm)
            }
            for (org, folder) in D.orgFolders(
                in: data.appendingPathComponent(D.agentSessionsFolder), fm,
                userMustBeUUID: true) {
                // The ordinary sessions, and the long-lived agent one level
                // down. Both keep a record beside a folder of the same name.
                for parent in [folder, folder.appendingPathComponent("agent")] {
                    readRecords(in: parent, accountId: org, install: install.id, fm)
                    roots += agentRoots(in: parent, accountId: org, install: install.id, fm)
                }
            }
            // The install's Claude Code writes here rather than `~/.claude`.
            // Its turns are Desktop's, attributed by the install's records
            // like any other Desktop session: one install can hold logins
            // for several accounts, so the root cannot name one.
            if let config = install.configDirectory {
                let projects = config.appendingPathComponent("projects").canonicalPathURL
                if D.isDirectory(projects, fm) {
                    roots.append(.init(root: config, projectsDirectory: projects))
                }
            }
        }
        var seen = Set<String>()
        return roots.filter { seen.insert($0.root.path).inserted }
            .sorted { $0.root.path < $1.root.path }
    }

    /// Every record file directly inside `folder`.
    private mutating func readRecords(
        in folder: URL, accountId: String, install: String, _ fm: FileManager
    ) {
        let files = (try? fm.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles])) ?? []
        for file in files where file.pathExtension == "json"
            && file.lastPathComponent.hasPrefix("local_") {
            let path = file.path
            let modified = (try? file.resourceValues(
                forKeys: [.contentModificationDateKey]))?.contentModificationDate
            if recordActivity[path]?.modified != modified {
                let at = DesktopSessionDirectory.lastActivityAt(in: file) ?? modified
                recordActivity[path] = at.map { (install, accountId, $0, modified) }
            }
            guard !readFiles.contains(path) else { continue }
            if let seen = emptyFiles[path], seen == modified { continue }
            guard let sessionId = DesktopSessionDirectory.cliSessionId(in: file) else {
                emptyFiles[path] = modified
                continue
            }
            emptyFiles[path] = nil
            readFiles.insert(path)
            recordedByInstall[install, default: [:]][sessionId] = accountId
        }
    }

    /// The `.claude` roots of the agent-mode sessions directly inside
    /// `folder`, recording each one's org and the sessions its transcripts
    /// name. Their records are read separately; this covers a session whose
    /// record is gone.
    private mutating func agentRoots(
        in folder: URL, accountId: String, install: String, _ fm: FileManager
    ) -> [ClaudePathResolver.ResolvedRoot] {
        let sessions = (try? fm.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles])) ?? []
        var out: [ClaudePathResolver.ResolvedRoot] = []
        for session in sessions where session.lastPathComponent.hasPrefix("local_") {
            let config = session.appendingPathComponent(".claude").canonicalPathURL
            let projects = config.appendingPathComponent("projects").canonicalPathURL
            guard DesktopSessionDirectory.isDirectory(projects, fm) else { continue }
            let root = ClaudePathResolver.ResolvedRoot(
                root: config, projectsDirectory: projects,
                fixedProjectPath: DesktopSessionDirectory.agentProjectPath)
            agentRootAccounts[config.path] = accountId
            out.append(root)
            // `<projects>/<project>/<session>.jsonl`: the file name is the
            // session id, which is what history is re-stamped by.
            for project in (try? fm.contentsOfDirectory(
                at: projects, includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles])) ?? [] {
                for transcript in (try? fm.contentsOfDirectory(
                    at: project, includingPropertiesForKeys: nil,
                    options: [.skipsHiddenFiles])) ?? []
                where transcript.pathExtension == "jsonl" {
                    let id = transcript.deletingPathExtension().lastPathComponent
                    guard UUID(uuidString: id) != nil else { continue }
                    recordedByInstall[install, default: [:]][id] = accountId
                }
            }
        }
        return out
    }
}
