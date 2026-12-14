import Foundation
import SwiftData

/// The data canary (#353): once a day, compare each recently finished session
/// with what Claude Code itself counted for it, and say so when they disagree.
///
/// **Which sessions** (#648). Every session whose main transcript was written
/// within the lookback, in any root the scan reads, and every session a
/// Claude Code config names. The configs alone were not enough: they keep only
/// the latest session per project, saved when its process exits, and a
/// session resumed for days keeps its counters from its first start. One Mac
/// running long-lived sessions judged none of its sessions for weeks: of its
/// config's 89 sessions, 65 were saved more than 7 days before, 19 were
/// untimed entries from Claude Code 2.1.197 and older, and the 5 saved that
/// week had no turns, while 26 sessions had written transcripts that week.
/// On a copy of that install the first run with these rules judged 7 (2 on
/// tokens too), all matching, and left 5 for the next day's byte budget.
/// Every one of them gets the request check; tokens are judged where counters
/// cover exactly the session (`SessionTotalsCanary`), taken from the
/// session's own transcript (`cost-state`) before any config.
///
/// **Cost.** Off the main actor, on a context of its own, about once a day.
/// Reads each config (~350 KB of JSON on a heavy install) and lists each
/// root's transcripts (a `stat` each), then only the sessions written or saved
/// since the last run: one `SessionInfo` fetch by id (twice: once to drop what
/// can't be judged before touching the disk, once for the final numbers), a
/// `stat` per project folder per session to find the transcripts, one
/// `JSONLFileCursor` fetch by path, then one streamed pass over each judged
/// session's transcripts (`TranscriptEvidenceReader`, at most
/// `Policy.maxTranscriptBytes`) and a `TokenSample` count per 500 of its
/// answered requests: counted by dedup key on its index, never fetched.
///
/// **What it reports** (`publish`): a local log line per judged session and a
/// summary; three health counters; on a mismatch, one `Telemetry.problem` per
/// token kind and ratio band per run, carrying only the kind, the band and the
/// Claude Code version. Never a count, a path, a project or a session id.
public enum DataCanary {

    public typealias Policy = SessionTotalsCanary.Policy
    public typealias SkipReason = SessionTotalsCanary.SkipReason

    /// Where a judged session's counters came from.
    public enum CountersSource: String, Sendable, Equatable {
        /// The session's own transcript: its last `cost-state` line.
        case transcript
        /// A Claude Code config's entry for the session's project.
        case config
        /// Neither: judged on its requests alone.
        case absent = "none"
    }

    public struct CheckedSession: Sendable, Equatable {
        public let sessionId: String
        public let ccVersion: String?
        public let comparison: SessionTotalsCanary.Comparison
        /// What the transcripts said: for the local log.
        public let evidence: SessionTotalsCanary.TranscriptEvidence
        public let counters: CountersSource
        /// Why its tokens were not judged; nil once the token check ran
        /// (judged, or found too small).
        public let tokenSkip: SkipReason?

        public init(sessionId: String, ccVersion: String?,
                    comparison: SessionTotalsCanary.Comparison,
                    evidence: SessionTotalsCanary.TranscriptEvidence = .none,
                    counters: CountersSource = .config,
                    tokenSkip: SkipReason? = nil) {
            self.sessionId = sessionId
            self.ccVersion = ccVersion
            self.comparison = comparison
            self.evidence = evidence
            self.counters = counters
            self.tokenSkip = tokenSkip
        }

        /// Judged for good, so the ledger records it: its token check ran, or
        /// never can, or it is a mismatch already. A session that matched on
        /// its requests while it waits for counters it can still get (still
        /// open, or gone on after its last save: `SkipReason.awaitsCounters`)
        /// is not: recorded then, its token check would never happen once it
        /// saved them at its exit. It is judged on its requests again each
        /// run until then.
        public var settled: Bool {
            !(tokenSkip?.awaitsCounters ?? false) || !comparison.matched
        }
    }

    public struct Report: Sendable, Equatable {
        /// Config files read.
        public var configFiles = 0
        /// Distinct sessions considered: those the configs named and those
        /// whose transcripts were written within the lookback.
        public var sessions = 0
        /// Of those, the ones found by their transcripts.
        public var transcriptSessions = 0
        /// Sessions judged on an earlier run, not judged again.
        public var alreadyJudged = 0
        public var checked: [CheckedSession] = []
        public var skipped: [SkipReason: Int] = [:]
        /// Sessions whose transcripts were read, or found too large to read,
        /// with nothing to judge: recorded like judged ones, so they are not
        /// read again every day.
        public var unjudgeable: [String] = []
        /// Transcript bytes read this run (`Policy.maxBytesPerRun`).
        public var bytesRead: Int64 = 0

        public var mismatched: [CheckedSession] { checked.filter { !$0.comparison.matched } }

        /// What the ledger records, so it is not read again: the sessions
        /// judged for good (`CheckedSession.settled`) and those read with
        /// nothing to judge.
        public var settledSessions: [String] {
            checked.filter(\.settled).map(\.sessionId) + unjudgeable
        }

        /// Judged on their requests alone, waiting for counters: read again on
        /// the next run.
        public var pendingSessions: [String] {
            checked.filter { !$0.settled }.map(\.sessionId)
        }

        public init() {}
    }

    /// Where to look.
    public struct Sources: Sendable {
        /// Claude Code's global configs.
        public var configFiles: [URL]
        /// The data roots whose `projects/` hold the transcripts.
        public var roots: [ClaudePathResolver.ResolvedRoot]

        public init(configFiles: [URL], roots: [ClaudePathResolver.ResolvedRoot]) {
            self.configFiles = configFiles
            self.roots = roots
        }

        /// Every root the scan reads, the way `ScanCoordinator` finds them —
        /// the environment's (correctness rule 4), a switcher's session
        /// profiles, Claude Desktop's — and the config each one's Claude Code
        /// keeps its totals in.
        public static func machine(
            homeDirectory: URL = FileManager.default.homeDirectoryForCurrentUser,
            environment: [String: String] = ProcessInfo.processInfo.environment,
            desktop: DesktopSessionDirectory? = .shared
        ) -> Sources {
            let resolver = ClaudePathResolver(environment: environment, homeDirectory: homeDirectory)
            let primary = (try? resolver.resolve()) ?? []
            let profiles = resolver.resolveAdditional(
                ExternalAccountDirectory.discoverProfileRoots(homeDirectory: homeDirectory))
            var seen = Set<String>()
            let roots = (primary + profiles + (desktop?.scanRoots ?? []))
                .filter { seen.insert($0.root.path).inserted }
            let configs = ClaudeSessionTotalsReader.configFiles(
                roots: roots, homeLayout: resolver.loginConfigRoot == nil,
                homeDirectory: homeDirectory)
            return Sources(configFiles: configs, roots: roots)
        }
    }

    // MARK: - Run

    /// Judge every session written within the lookback, and every session the
    /// configs name that was saved within it, unless it is in `alreadyJudged`.
    /// Synchronous and blocking: call it off the main actor. `cursorPath` maps
    /// a transcript's path to the key its cursor is stored under; identity
    /// except for a probe run against a copied tree.
    public static func run(
        container: ModelContainer,
        sources: Sources,
        alreadyJudged: Set<String> = [],
        now: Date = Date(),
        policy: Policy = .standard,
        cursorPath: (String) -> String = { $0 }
    ) -> Report {
        var report = Report()
        report.configFiles = sources.configFiles.count

        // The latest save per session: two configs can name one session only
        // if a root was copied, and then the later save is the fuller one.
        var latest: [String: ClaudeSessionTotals] = [:]
        for url in sources.configFiles {
            for totals in ClaudeSessionTotalsReader.read(configAt: url) {
                if let held = latest[totals.sessionId],
                   (held.savedAt ?? .distantPast) >= (totals.savedAt ?? .distantPast) { continue }
                latest[totals.sessionId] = totals
            }
        }
        let oldest = now.addingTimeInterval(-policy.lookback)
        let written = recentSessions(roots: sources.roots, since: oldest)
        report.transcriptSessions = written.count
        let ids = Set(latest.keys).union(written)
        report.sessions = ids.count

        // Cheap filters first: nothing below this touches the store or disk
        // for a session saved weeks ago and not written since.
        var candidates: [String] = []
        for id in ids.sorted() {
            if alreadyJudged.contains(id) { report.alreadyJudged += 1; continue }
            if !written.contains(id), let totals = latest[id] {
                // Age before timing: see `spanSkip`.
                if let when = totals.savedAt ?? totals.startedAt, when < oldest {
                    report.skipped[.tooOld, default: 0] += 1; continue
                }
                guard totals.savedAt != nil else { report.skipped[.noTiming, default: 0] += 1; continue }
            }
            candidates.append(id)
        }
        guard !candidates.isEmpty else { return report }

        let context = ModelContext(container)
        // Span rules need only the rollup. For a session only a config names,
        // these three rule out both checks: its counters are not final yet,
        // or it is history, with no transcript written since. A session
        // written within the lookback always reaches its transcripts: the
        // request check needs only them and the store.
        let first = sessionTotals(ids: candidates, context: context)
        var survivors: [String] = []
        for id in candidates {
            if !written.contains(id), let claude = latest[id] {
                switch SessionTotalsCanary.spanSkip(
                    claude: claude, pacer: first[id], now: now, policy: policy) {
                case let skip? where skip == .noTiming || skip == .tooOld || skip == .notFinished:
                    report.skipped[skip, default: 0] += 1
                    continue
                default:
                    break
                }
            }
            survivors.append(id)
        }
        guard !survivors.isEmpty else { return report }

        // Cursors before the final rollup read: a cursor at a file's end means
        // the rows it covered were saved, so a rollup read after it holds them.
        let files = locateTranscripts(sessionIds: Set(survivors), roots: sources.roots)
        let cursors = cursorOffsets(paths: files.values.flatMap { $0.map { cursorPath($0.path) } },
                                    context: context)
        let final = sessionTotals(ids: survivors, context: context)

        for id in survivors {
            let sessionFiles = files[id] ?? []
            let pacer = final[id]
            if pacer == nil, sessionFiles.isEmpty {
                report.skipped[.noSession, default: 0] += 1
                continue
            }
            let state = transcriptState(sessionFiles, cursors: cursors, cursorPath: cursorPath)
            if let skip = SessionTotalsCanary.transcriptSkip(state, now: now, policy: policy) {
                report.skipped[skip, default: 0] += 1
                continue
            }
            let bytes = sessionFiles.reduce(Int64(0)) { $0 + $1.size }
            guard bytes <= policy.maxTranscriptBytes else {
                report.skipped[.tooLarge, default: 0] += 1
                report.unjudgeable.append(id)
                continue
            }
            // The first session is always read, so a run makes progress.
            guard report.bytesRead == 0 || report.bytesRead + bytes <= policy.maxBytesPerRun else {
                report.skipped[.overBudget, default: 0] += 1
                continue
            }
            report.bytesRead += bytes
            guard let gathered = gatherEvidence(
                sessionId: id, files: sessionFiles, config: latest[id], now: now,
                policy: policy, context: context) else {
                report.skipped[.notFinished, default: 0] += 1
                continue
            }
            let evidence = gathered.evidence
            let claude = gathered.counters ?? .uncounted(sessionId: id)
            // On the final rollup: rows can have arrived since the first read.
            var tokenSkip: SkipReason? = gathered.counters == nil
                ? .noCounters
                : SessionTotalsCanary.spanSkip(claude: claude, pacer: pacer, now: now, policy: policy)
            // The session went on after its counters were saved.
            if tokenSkip == nil, gathered.turnsAfterCounters { tokenSkip = .turnsAfterSave }
            // A fork's counters start from its parent's: tokens do not compare.
            if tokenSkip == nil, evidence.derived { tokenSkip = .derived }
            if tokenSkip == nil {
                tokenSkip = SessionTotalsCanary.countersSkip(claude: claude, evidence: evidence,
                                                             policy: policy)
            }
            guard let comparison = SessionTotalsCanary.compare(
                claude: claude, pacer: pacer ?? .nothing(during: claude), evidence: evidence,
                judgeTokens: tokenSkip == nil, policy: policy) else {
                report.skipped[tokenSkip ?? .tooSmall, default: 0] += 1
                // Read again while it can still get counters (`settled`).
                if !(tokenSkip?.awaitsCounters ?? false) { report.unjudgeable.append(id) }
                continue
            }
            report.checked.append(CheckedSession(
                sessionId: id, ccVersion: pacer?.ccVersion,
                comparison: comparison, evidence: evidence, counters: gathered.source,
                tokenSkip: tokenSkip))
        }
        return report
    }

    /// One session's read: the transcripts' evidence, and the counters its
    /// tokens are judged on.
    struct Gathered: Equatable {
        var evidence: SessionTotalsCanary.TranscriptEvidence
        /// The session's own last `cost-state`, else the config's entry; nil
        /// when there is neither.
        var counters: ClaudeSessionTotals?
        var source: CountersSource
        /// The transcript answers requests after its last `cost-state`.
        var turnsAfterCounters: Bool
    }

    /// The transcripts' evidence for one session, with the request check's
    /// answer from the store: how many requests answered within the lookback
    /// have no row. nil when a transcript changed while it was read: the
    /// session was resumed, and is judged on a later run.
    ///
    /// Each file is read only up to the size its cursor was checked against.
    /// A resumed session's new turns, past that size, may not be in the store
    /// yet; reading them would report Pacer's lag as lost requests.
    ///
    /// The counters are the transcript's last `cost-state` when it has one:
    /// written at the same exit as the config's, for every session rather than
    /// the latest per project, and placed in the transcript, so its save time
    /// is known. Else `config`, the entry a config holds for the session.
    /// Markers count inside the chosen counters' window. Requests answered
    /// before the lookback are history (`Policy.lookback`): a session resumed
    /// for weeks is judged on its recent requests.
    static func gatherEvidence(
        sessionId: String, files: [TranscriptFile], config: ClaudeSessionTotals?,
        now: Date, policy: Policy, context: ModelContext
    ) -> Gathered? {
        let scan = TranscriptEvidenceReader.read(
            files.map { .init(url: URL(fileURLWithPath: $0.path), upTo: $0.size) },
            sessionId: sessionId, window: nil)
        // Changed while read: the counters may be about to change too.
        guard files.allSatisfy({ unchanged($0) }) else { return nil }
        let counters = scan.counters ?? config
        // A negative duration in a hand-edited or corrupt config must not trap
        // the range; markers are then counted over the whole session.
        var window: ClosedRange<Date>?
        if let start = counters?.startedAt, let saved = counters?.savedAt, saved >= start {
            window = start.addingTimeInterval(-policy.clockSlack)...saved.addingTimeInterval(policy.clockSlack)
        }
        let markers = scan.markers(in: window)
        let keys = scan.answeredKeys(since: now.addingTimeInterval(-policy.lookback))
        let transcribed = scan.transcribed
        let evidence = SessionTotalsCanary.TranscriptEvidence(
            answeredRequests: keys.count,
            missingRequests: keys.isEmpty ? 0 : missingRequests(keys: keys, context: context),
            unansweredRequests: scan.unanswered,
            compactions: markers.compactions,
            recaps: markers.recaps,
            webSearches: markers.webSearches,
            transcribedOutput: transcribed.output,
            transcribedInput: transcribed.input,
            transcribedCacheRead: transcribed.cacheRead,
            transcribedCacheWrite: transcribed.cacheWrite,
            desktop: scan.desktop,
            derived: scan.derived)
        return Gathered(
            evidence: evidence, counters: counters,
            source: scan.counters != nil ? .transcript : (config != nil ? .config : .absent),
            turnsAfterCounters: scan.counters != nil && scan.turnsAfterCounters)
    }

    /// Whether `file` still has the size and modification time it was found
    /// with.
    static func unchanged(_ file: TranscriptFile) -> Bool {
        guard let values = try? URL(fileURLWithPath: file.path).resourceValues(
                forKeys: [.fileSizeKey, .contentModificationDateKey]),
              let size = values.fileSize, let modified = values.contentModificationDate
        else { return false }
        return Int64(size) == file.size && modified == file.modified
    }

    // MARK: - Store reads

    private static func sessionTotals(
        ids: [String], context: ModelContext
    ) -> [String: SessionTotalsCanary.PacerTotals] {
        var out: [String: SessionTotalsCanary.PacerTotals] = [:]
        for chunk in chunked(ids) {
            let descriptor = FetchDescriptor<SessionInfo>(
                predicate: #Predicate { chunk.contains($0.sessionId) })
            for info in (try? context.fetch(descriptor)) ?? [] {
                out[info.sessionId] = SessionTotalsCanary.PacerTotals(info)
            }
        }
        return out
    }

    private static func cursorOffsets(paths: [String], context: ModelContext) -> [String: Int64] {
        var out: [String: Int64] = [:]
        for chunk in chunked(paths) {
            let descriptor = FetchDescriptor<JSONLFileCursor>(
                predicate: #Predicate { chunk.contains($0.path) })
            for cursor in (try? context.fetch(descriptor)) ?? [] {
                out[cursor.path] = cursor.byteOffset
            }
        }
        return out
    }

    /// How many of `keys` (answered requests' dedup keys) have no row in the
    /// store, under any session. Counted, not fetched: an index lookup per
    /// batch, no rows materialised, so a session of 100k requests costs a few
    /// hundred counts once a day. nil when the store could not be asked, which
    /// leaves the request check unjudged rather than reporting every request
    /// lost. A key the store holds twice can hide one missing in its batch;
    /// the store repairs duplicates, so that is a transient blind spot.
    static func missingRequests(keys: Set<String>, context: ModelContext) -> Int? {
        var missing = 0
        for chunk in chunked(Array(keys)) {
            let wanted: [String?] = chunk
            let descriptor = FetchDescriptor<TokenSample>(
                predicate: #Predicate { wanted.contains($0.dedupKey) })
            guard let found = try? context.fetchCount(descriptor) else { return nil }
            missing += max(0, chunk.count - found)
        }
        return missing
    }

    /// Batches for an `IN (…)` predicate, well under SQLite's variable limit.
    private static func chunked(_ items: [String], size: Int = 500) -> [[String]] {
        stride(from: 0, to: items.count, by: size).map {
            Array(items[$0..<min($0 + size, items.count)])
        }
    }

    // MARK: - Transcripts on disk

    /// The sessions whose main transcript, `<projects>/<folder>/<id>.jsonl`,
    /// was modified at or after `since`, in any root. One directory listing
    /// per project folder; nothing is opened. A session whose only recent
    /// writes are its subagents' is not here: its main transcript is written
    /// at least when its process exits.
    static func recentSessions(
        roots: [ClaudePathResolver.ResolvedRoot], since: Date
    ) -> Set<String> {
        let fm = FileManager.default
        var out = Set<String>()
        var seenRoots = Set<String>()
        for root in roots where seenRoots.insert(root.projectsDirectory.path).inserted {
            let folders = (try? fm.contentsOfDirectory(
                at: root.projectsDirectory, includingPropertiesForKeys: [.isDirectoryKey],
                options: [.skipsHiddenFiles])) ?? []
            for folder in folders {
                let entries = (try? fm.contentsOfDirectory(
                    at: folder, includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey],
                    options: [.skipsHiddenFiles])) ?? []
                for entry in entries where entry.pathExtension == "jsonl" {
                    guard let values = try? entry.resourceValues(
                            forKeys: [.contentModificationDateKey, .isRegularFileKey]),
                          values.isRegularFile == true,
                          let modified = values.contentModificationDate, modified >= since
                    else { continue }
                    out.insert(entry.deletingPathExtension().lastPathComponent)
                }
            }
        }
        return out
    }

    struct TranscriptFile: Equatable {
        let path: String
        let size: Int64
        let modified: Date
    }

    /// Each session's transcripts: `<projects>/<folder>/<id>.jsonl` and every
    /// `.jsonl` under `<projects>/<folder>/<id>/` (subagents, workflows), in
    /// any root and any project folder. Searched rather than derived from the
    /// project's path, because Claude Code files a session under the folder of
    /// the directory it started in, which a worktree or `cd` makes differ from
    /// the project the config files it under (3 of 17 on a real install).
    /// Paths are spelled the way `JSONLScanner` keys its cursors.
    static func locateTranscripts(
        sessionIds: Set<String>,
        roots: [ClaudePathResolver.ResolvedRoot]
    ) -> [String: [TranscriptFile]] {
        guard !sessionIds.isEmpty else { return [:] }
        let fm = FileManager.default
        var out: [String: [TranscriptFile]] = [:]
        var seenRoots = Set<String>()
        var seenFiles = Set<String>()
        func add(_ url: URL, to sessionId: String) {
            guard url.pathExtension == "jsonl",
                  let values = try? url.resourceValues(
                    forKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey]),
                  values.isRegularFile == true,
                  let size = values.fileSize,
                  let modified = values.contentModificationDate
            else { return }
            let path = url.standardizedFileURL.path
            guard seenFiles.insert(path).inserted else { return }
            out[sessionId, default: []].append(
                TranscriptFile(path: path, size: Int64(size), modified: modified))
        }
        for root in roots where seenRoots.insert(root.projectsDirectory.path).inserted {
            let folders = (try? fm.contentsOfDirectory(
                at: root.projectsDirectory, includingPropertiesForKeys: [.isDirectoryKey],
                options: [.skipsHiddenFiles])) ?? []
            for folder in folders {
                for id in sessionIds {
                    add(folder.appendingPathComponent("\(id).jsonl"), to: id)
                    let nested = folder.appendingPathComponent(id, isDirectory: true)
                    var isDirectory: ObjCBool = false
                    guard fm.fileExists(atPath: nested.path, isDirectory: &isDirectory),
                          isDirectory.boolValue,
                          let walk = fm.enumerator(
                            at: nested,
                            includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey,
                                                         .contentModificationDateKey],
                            options: [.skipsHiddenFiles])
                    else { continue }
                    while let next = walk.nextObject() as? URL { add(next, to: id) }
                }
            }
        }
        return out
    }

    static func transcriptState(
        _ files: [TranscriptFile],
        cursors: [String: Int64],
        cursorPath: (String) -> String
    ) -> SessionTotalsCanary.TranscriptState {
        var state = SessionTotalsCanary.TranscriptState(files: files.count)
        for file in files {
            if state.newestModification.map({ file.modified > $0 }) ?? true {
                state.newestModification = file.modified
            }
            guard let offset = cursors[cursorPath(file.path)] else {
                state.filesUnread += 1
                continue
            }
            // The scanner's cursor stops before a trailing partial line, so a
            // file is read to its end exactly when the offset is its size.
            if offset != file.size { state.filesBehind += 1 }
        }
        return state
    }
}
