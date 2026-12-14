import Foundation

/// Claude Code's own token totals for one session, as it keeps them in its
/// global config (#353).
///
/// Claude Code's `.claude.json` holds, per project (`projects["<path>"]`), the
/// counters of the last process that saved there: `lastSessionId`, the four
/// `lastTotal…Tokens`, `lastModelUsage` per model, `lastStartTime` (ms since
/// 1970) and `lastDuration` (ms). Only the latest session per project is kept,
/// so this is a canary, not a ledger: enough to notice, within a day, that the
/// transcripts Pacer reads stopped matching what Claude Code itself counted.
///
/// **What the counters cover** (measured on a real install, 2026-11-13):
/// - every API call the process made, subagents included. Subagent transcripts
///   carry the parent's `sessionId`, so Pacer's sums for that id include them
///   too: like for like.
/// - also Claude Code's own background calls, which write no usage to any
///   transcript: titles and summaries on its small model (Haiku), and on the
///   main model compactions, "while you were away" recaps, and classifier and
///   suggestion calls, all re-reading the cached context. Compactions and
///   recaps add main-model output too, a few percent of a session's (measured
///   2026-11-23, `SessionTotalsCanary`). That is why input and cache are judged
///   in one direction only, and output above allows for what the transcripts'
///   markers say those calls spent.
/// - the process's whole life, from `lastStartTime` for `lastDuration`. A
///   session that a long-lived process resumed, or one it ran after other
///   work, is not like for like; `SessionTotalsCanary.eligibility` tells.
/// - **not** what came before a `/clear`. `/clear` saves the outgoing
///   session's counters under its own id, then resets them and the start
///   time for the new one (2.1.325's `/clear` does both). A real 2.1.312
///   session begun by `/clear`, 2.5 min after the previous session's last
///   turn in the same process, had `lastStartTime` 0.3 s *after* the
///   `/clear` line, and matched its own transcripts (output 1.010, cache
///   writes 1.001) where the previous session's turns would have made its
///   output 1.66. So a session begun by `/clear` is like for like, and is
///   judged like any other: it is not a reason to skip.
///
/// The project key (a path) is read and dropped: nothing here keeps it.
///
/// **A resumed session's counters are its whole life** (measured 2026-12-13,
/// #648). On a resume Claude Code restores the session's counters and start
/// time and keeps adding, so `lastStartTime` is when the session first began
/// and `lastDuration` is the sum of its processes' run times, not the time
/// since. `startedAt + duration` is then not when they were saved: on one Mac
/// it fell before the transcript line just ahead of the same counters for 86
/// of 244 saves, by up to weeks.
///
/// **The transcript holds them too** (`cost-state` lines, Claude Code 2.1.3xx;
/// `init(costState:savedAt:)`). Each process that exits cleanly appends the
/// same counters to the session's own transcript, with the per-model split and
/// the 5-minute/1-hour cache writes, where the config keeps only the latest
/// session per project. A process that is killed writes neither.
public struct ClaudeSessionTotals: Sendable, Equatable {
    public let sessionId: String
    public let inputTokens: Int64
    public let outputTokens: Int64
    public let cacheReadTokens: Int64
    /// One number: Claude Code does not split 5-minute and 1-hour writes.
    public let cacheCreationTokens: Int64
    /// `lastModelUsage[model].outputTokens`, by model id as Claude Code wrote
    /// it (`[1m]` suffixes and all).
    public let outputTokensByModel: [String: Int64]
    /// `lastModelUsage[model].webSearchRequests`: the web searches Claude Code
    /// ran, by the model it ran them on. Empty when no model reports the field.
    public let webSearchRequestsByModel: [String: Int64]
    /// When the process that saved these counters started (for a resumed
    /// session, when the session first began); nil if not written.
    public let startedAt: Date?
    /// How long that process had run when it saved them (for a resumed
    /// session, the sum of its processes' run times).
    public let duration: TimeInterval?
    /// When they were saved, where something better than `startedAt +
    /// duration` says so: the transcript a `cost-state` line was read from.
    public let savedAtOverride: Date?

    public init(
        sessionId: String,
        inputTokens: Int64,
        outputTokens: Int64,
        cacheReadTokens: Int64,
        cacheCreationTokens: Int64,
        outputTokensByModel: [String: Int64] = [:],
        webSearchRequestsByModel: [String: Int64] = [:],
        startedAt: Date? = nil,
        duration: TimeInterval? = nil,
        savedAt: Date? = nil
    ) {
        self.sessionId = sessionId
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheCreationTokens = cacheCreationTokens
        self.outputTokensByModel = outputTokensByModel
        self.webSearchRequestsByModel = webSearchRequestsByModel
        self.startedAt = startedAt
        self.duration = duration
        self.savedAtOverride = savedAt
    }

    /// Counters from a `cost-state` line's fields (`modelUsage` per model,
    /// `startTime` and `totalDuration` in ms), saved at `savedAt`. nil without
    /// `modelUsage`: there is nothing to compare.
    public init?(costState fields: [String: Any], sessionId: String, savedAt: Date?) {
        guard let usage = fields["modelUsage"] as? [String: Any] else { return nil }
        var input: Int64 = 0, output: Int64 = 0, cacheRead: Int64 = 0, cacheCreation: Int64 = 0
        var byModel: [String: Int64] = [:]
        var searches: [String: Int64] = [:]
        // Saturating: these are another program's numbers, and a corrupt line
        // must not trap Pacer.
        for (model, value) in usage {
            guard let counts = value as? [String: Any] else { continue }
            input = input.saturatingAdd(Self.int64(counts["inputTokens"]) ?? 0)
            cacheRead = cacheRead.saturatingAdd(Self.int64(counts["cacheReadInputTokens"]) ?? 0)
            cacheCreation = cacheCreation.saturatingAdd(Self.int64(counts["cacheCreationInputTokens"]) ?? 0)
            if let tokens = Self.int64(counts["outputTokens"]) {
                output = output.saturatingAdd(tokens)
                byModel[model] = (byModel[model] ?? 0).saturatingAdd(tokens)
            }
            if let count = Self.int64(counts["webSearchRequests"]) {
                searches[model] = (searches[model] ?? 0).saturatingAdd(count)
            }
        }
        self.init(
            sessionId: sessionId,
            inputTokens: input,
            outputTokens: output,
            cacheReadTokens: cacheRead,
            cacheCreationTokens: cacheCreation,
            outputTokensByModel: byModel,
            webSearchRequestsByModel: searches,
            startedAt: Self.double(fields["startTime"]).map { Date(timeIntervalSince1970: $0 / 1000) },
            duration: Self.double(fields["totalDuration"]).map { $0 / 1000 },
            savedAt: savedAt)
    }

    /// Nothing counted: the stand-in for a session with no counters, which is
    /// judged on its requests alone.
    public static func uncounted(sessionId: String) -> ClaudeSessionTotals {
        ClaudeSessionTotals(sessionId: sessionId, inputTokens: 0, outputTokens: 0,
                            cacheReadTokens: 0, cacheCreationTokens: 0)
    }

    /// When the counters were saved: the end of the window they cover. For a
    /// resumed session `startedAt + duration` falls before the save (the type's
    /// comment), so a known save time wins.
    public var savedAt: Date? {
        if let savedAtOverride { return savedAtOverride }
        guard let startedAt, let duration else { return nil }
        return startedAt.addingTimeInterval(duration)
    }

    /// Web searches Claude Code ran on a model the output comparison counts,
    /// that is any but its small one. nil when the counters do not say which
    /// model ran their searches.
    ///
    /// Claude Code runs each WebSearch as an API request of its own that
    /// writes no usage to any transcript. Measured 2026-12-13 (#648): it books
    /// every one on its small model (1,220 of 1,220 in one Mac's `cost-state`
    /// lines, 1,849 of 1,849 in its config), which
    /// `outputTokensExcludingSmallModel` already leaves out. Searches on any
    /// other model are output the transcripts cannot show.
    public var webSearchRequestsExcludingSmallModel: Int64? {
        guard !webSearchRequestsByModel.isEmpty else { return nil }
        return webSearchRequestsByModel
            .filter { !Self.isSmallFastModel($0.key) }
            .reduce(Int64(0)) { $0.saturatingAdd($1.value) }
    }

    /// Output on every model but Claude Code's small one.
    ///
    /// Claude Code runs its own titles, summaries and other housekeeping on
    /// its small fast model (Haiku unless the user configured another), and
    /// those calls write no transcript: on a real install they were 100–2000×
    /// the Haiku output any transcript held. Leaving that model out is what
    /// makes the output comparison like for like. The cost is that a defect
    /// only in Haiku subagents would go unseen; every other model's still shows.
    public var outputTokensExcludingSmallModel: Int64 {
        let small = outputTokensByModel
            .filter { Self.isSmallFastModel($0.key) }
            .reduce(Int64(0)) { $0.saturatingAdd($1.value) }
        return max(0, outputTokens.saturatingSubtract(small))
    }

    /// Whether `model` is Claude Code's default small fast model.
    public static func isSmallFastModel(_ model: String) -> Bool {
        model.lowercased().contains("haiku")
    }

    static func int64(_ value: Any?) -> Int64? {
        // JSONSerialization hands numbers back as NSNumber, integer or not.
        (value as? NSNumber).map { $0.int64Value }
    }

    static func double(_ value: Any?) -> Double? {
        (value as? NSNumber).map { $0.doubleValue }
    }
}

/// Finds and reads Claude Code's global configs for the canary.
public enum ClaudeSessionTotalsReader {

    /// Every project's latest session totals in one config file's contents.
    /// Entries without a session id or without the four totals are skipped;
    /// a file that is not JSON gives nothing. Never throws: a config caught
    /// mid-rewrite is an ordinary state, and the next run reads it again.
    public static func parse(_ data: Data) -> [ClaudeSessionTotals] {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let projects = root["projects"] as? [String: Any]
        else { return [] }
        var out: [ClaudeSessionTotals] = []
        for case let entry as [String: Any] in projects.values {
            guard let sessionId = entry["lastSessionId"] as? String, !sessionId.isEmpty,
                  let input = int64(entry["lastTotalInputTokens"]),
                  let output = int64(entry["lastTotalOutputTokens"]),
                  let cacheRead = int64(entry["lastTotalCacheReadInputTokens"]),
                  let cacheCreation = int64(entry["lastTotalCacheCreationInputTokens"])
            else { continue }
            var byModel: [String: Int64] = [:]
            var searches: [String: Int64] = [:]
            if let usage = entry["lastModelUsage"] as? [String: Any] {
                for (model, value) in usage {
                    guard let fields = value as? [String: Any] else { continue }
                    if let tokens = int64(fields["outputTokens"]) {
                        byModel[model] = (byModel[model] ?? 0).saturatingAdd(tokens)
                    }
                    if let count = int64(fields["webSearchRequests"]) {
                        searches[model] = (searches[model] ?? 0).saturatingAdd(count)
                    }
                }
            }
            let startedAt = double(entry["lastStartTime"])
                .map { Date(timeIntervalSince1970: $0 / 1000) }
            let duration = double(entry["lastDuration"]).map { $0 / 1000 }
            out.append(ClaudeSessionTotals(
                sessionId: sessionId,
                inputTokens: input,
                outputTokens: output,
                cacheReadTokens: cacheRead,
                cacheCreationTokens: cacheCreation,
                outputTokensByModel: byModel,
                webSearchRequestsByModel: searches,
                startedAt: startedAt,
                duration: duration))
        }
        return out
    }

    /// `parse` of the file at `url`; empty when it cannot be read.
    public static func read(configAt url: URL) -> [ClaudeSessionTotals] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return parse(data)
    }

    /// The global config of every data root Pacer scans, each once.
    ///
    /// Where Claude Code keeps it is `ActiveAccountObserver.configCandidates`:
    /// `~/.claude.json` beside the home layout's `~/.claude` (and its XDG
    /// sibling), `<root>/.claude.json` inside any root a `CLAUDE_CONFIG_DIR`
    /// names — a switcher's session profile, a Desktop install's own config
    /// directory, an agent-mode session's `.claude`. `homeLayout` is false
    /// when Pacer itself runs with `CLAUDE_CONFIG_DIR`, which is exclusive:
    /// the home config then belongs to nothing being scanned.
    public static func configFiles(
        roots: [ClaudePathResolver.ResolvedRoot],
        homeLayout: Bool,
        homeDirectory: URL,
        observer: ActiveAccountObserver = ActiveAccountObserver()
    ) -> [URL] {
        var seen = Set<String>()
        var out: [URL] = []
        func add(_ found: (url: URL, modifiedAt: Date)?) {
            guard let url = found?.url, seen.insert(url.canonicalPathURL.path).inserted else { return }
            out.append(url)
        }
        if homeLayout {
            add(observer.currentConfig(forRoot: nil, homeDirectory: homeDirectory))
        }
        for root in roots {
            add(observer.currentConfig(forRoot: root.root, homeDirectory: homeDirectory))
        }
        return out
    }

    private static func int64(_ value: Any?) -> Int64? { ClaudeSessionTotals.int64(value) }

    private static func double(_ value: Any?) -> Double? { ClaudeSessionTotals.double(value) }
}

extension FixedWidthInteger {
    /// `self + other`, held at the type's bounds instead of trapping. The
    /// canary adds up numbers other programs wrote (Claude Code's counters, a
    /// transcript's usage), and a corrupt one must not crash Pacer.
    func saturatingAdd(_ other: Self) -> Self {
        let (sum, overflow) = addingReportingOverflow(other)
        guard overflow else { return sum }
        return other > 0 ? .max : .min
    }

    /// `self - other`, held at the type's bounds instead of trapping.
    func saturatingSubtract(_ other: Self) -> Self {
        let (difference, overflow) = subtractingReportingOverflow(other)
        guard overflow else { return difference }
        return other > 0 ? .min : .max
    }
}
