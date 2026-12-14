import Foundation
import SwiftData

/// What the data canary says, and to whom (#353). Signal list:
/// `docs/telemetry-plan.md`, "Data canary".
public extension DataCanary {

    /// The issue's message, fixed so the same upstream defect on many Macs is
    /// one Sentry issue, told apart by its tags.
    static let mismatchMessage = "Session totals disagree with Claude Code"

    /// Health counters (not usage: Sentry metrics, `counter.*` in PostHog's
    /// check-in), drained by the daily check-in.
    enum Counter {
        /// Runs that read at least one config or judged a session.
        public static let runs = "data.canary.runs"
        /// Sessions judged, each once (`newlyChecked`).
        public static let checked = "data.canary.checked"
        /// Sessions judged with at least one kind out of tolerance.
        public static let mismatched = "data.canary.mismatched"
    }

    /// The problem's tags: the kind (a token kind, or `requests`), the ratio band, and the Claude Code
    /// version the session's turns were written by. Nothing else; a version
    /// that is not plain dotted digits is sent as `other`.
    static func problemAttributes(
        kind: SessionTotalsCanary.TokenKind, band: String, ccVersion: String?
    ) -> Telemetry.Attributes {
        [
            "canary.kind": .string(kind.rawValue),
            "canary.ratio_band": .string(band),
            "canary.cc_version": .string(enumerableVersion(ccVersion)),
        ]
    }

    static func enumerableVersion(_ version: String?) -> String {
        guard let version, !version.isEmpty else { return "unknown" }
        let parts = version.split(separator: ".", omittingEmptySubsequences: false)
        let plain = (2...4).contains(parts.count)
            && parts.allSatisfy { !$0.isEmpty && $0.count <= 6 && $0.allSatisfy(\.isASCII) && $0.allSatisfy(\.isNumber) }
        return plain ? version : "other"
    }

    /// Log, count and report one run. The log is local and may name a session
    /// by its id's first eight characters; nothing that leaves does.
    /// `counted`: sessions an earlier run judged on their requests alone and
    /// counted (`DataCanaryLedger.pending`), judged again this run.
    static func publish(_ report: Report, counted: Set<String> = [], elapsed: TimeInterval? = nil) {
        for session in report.checked { Log.write("DataCanary", logLine(session)) }
        Log.write("DataCanary", summaryLine(report, elapsed: elapsed))

        guard reports(report) else { return }
        TelemetryCounters.add(Counter.runs)
        TelemetryCounters.add(Counter.checked, newlyChecked(report, counted: counted))
        TelemetryCounters.add(Counter.mismatched, report.mismatched.count)
        for problem in problems(report) {
            Telemetry.problem(mismatchMessage, attributes: problem)
        }
    }

    /// Whether a run is counted and its mismatches sent: it read a config, or
    /// judged a session. Sessions are found by their transcripts too (#648),
    /// so a Mac with no readable config can still judge one, and a mismatch
    /// found there must not go unreported.
    static func reports(_ report: Report) -> Bool {
        report.configFiles > 0 || !report.checked.isEmpty
    }

    /// Sessions judged this run that no earlier run counted: each session is
    /// counted once, however many runs judge its requests while it waits for
    /// counters. A mismatch needs no such rule: it settles the session
    /// (`CheckedSession.settled`), and a pending one had matched until then.
    static func newlyChecked(_ report: Report, counted: Set<String>) -> Int {
        report.checked.filter { !counted.contains($0.sessionId) }.count
    }

    /// One problem per kind and band per run: ten sessions hit by one defect
    /// are one signal, and the counters carry how many.
    static func problems(_ report: Report) -> [Telemetry.Attributes] {
        var seen = Set<String>()
        var out: [Telemetry.Attributes] = []
        for session in report.mismatched {
            for mismatch in session.comparison.mismatches
            where seen.insert("\(mismatch.kind.rawValue)|\(mismatch.band)").inserted {
                out.append(problemAttributes(kind: mismatch.kind, band: mismatch.band,
                                             ccVersion: session.ccVersion))
            }
        }
        return out
    }

    static func logLine(_ session: CheckedSession) -> String {
        // Only the kinds judged: a session judged on requests alone has no
        // token ratios, and printing 1.000 for them would claim a match.
        var ratios = SessionTotalsCanary.TokenKind.allCases.compactMap { kind in
            session.comparison.ratios[kind].map { "\(kind.rawValue)=\(format($0))" }
        }.joined(separator: " ")
        let e = session.evidence
        if e.answeredRequests > 0 || e.unansweredRequests > 0 {
            ratios += " (requests \(e.answeredRequests) answered, \(e.missingRequests.map(String.init) ?? "?") missing, "
                + "\(e.unansweredRequests) unanswered)"
        }
        if e.compactions > 0 || e.recaps > 0 || e.webSearches > 0 || e.desktop {
            ratios += " (compactions \(e.compactions), recaps \(e.recaps)"
                + (e.webSearches > 0 ? ", web searches \(e.webSearches)" : "")
                + "\(e.desktop ? ", desktop" : ""))"
        }
        if let skip = session.tokenSkip {
            ratios += " (tokens \(skip.rawValue)\(session.settled ? "" : ", read again next run"))"
        }
        let verdict = session.comparison.matched
            ? "match"
            : "MISMATCH " + session.comparison.mismatches.map {
                "\($0.kind.rawValue) \(format($0.ratio)) (\($0.band))"
            }.joined(separator: ", ")
        return "session \(session.sessionId.prefix(8)) cc \(session.ccVersion ?? "?") "
            + "counters \(session.counters.rawValue): \(ratios) → \(verdict)"
    }

    static func summaryLine(_ report: Report, elapsed: TimeInterval? = nil) -> String {
        let skipped = report.skipped.sorted { $0.key < $1.key }
            .map { "\($0.key.rawValue) \($0.value)" }.joined(separator: ", ")
        var line = "run: \(report.configFiles) config(s), \(report.sessions) session(s) "
            + "(\(report.transcriptSessions) written within the lookback); "
            + "checked \(report.checked.count) (mismatch \(report.mismatched.count), "
            + "awaiting counters \(report.pendingSessions.count)); "
            + "already judged \(report.alreadyJudged); skipped: \(skipped.isEmpty ? "none" : skipped)"
        if report.bytesRead > 0 {
            line += String(format: "; read %.1f MB", Double(report.bytesRead) / 1_048_576)
        }
        if let elapsed { line += String(format: "; %.0f ms", elapsed * 1000) }
        return line
    }

    private static func format(_ ratio: Double) -> String {
        ratio.isFinite ? String(format: "%.3f", ratio) : "inf"
    }
}

/// The sessions already judged, so each is judged once (#353): the counters
/// count sessions, not runs, and a mismatch is reported once. Kept in the
/// app's defaults as id → when, and pruned once past the lookback, after
/// which `DataCanary.run` would not pick the session up anyway.
///
/// A session judged on its requests alone while it waits for counters it can
/// still get (`DataCanary.CheckedSession.settled`) is not recorded as judged:
/// it is read again on later runs, so its token check runs once it saves them.
/// It is kept apart as pending, so it is counted once
/// (`DataCanary.newlyChecked`), and pruned a lookback after the last run that
/// judged it.
public struct DataCanaryLedger: @unchecked Sendable {
    // @unchecked: `UserDefaults` is documented thread-safe.
    public static let key = "pacer.dataCanary.judged"
    public static let pendingKey = "pacer.dataCanary.pending"
    private let defaults: UserDefaults
    private let keepFor: TimeInterval

    public init(defaults: UserDefaults = PacerPreferences.store,
                keepFor: TimeInterval = SessionTotalsCanary.Policy.standard.lookback + 86_400) {
        self.defaults = defaults
        self.keepFor = keepFor
    }

    public func judged(now: Date = Date()) -> Set<String> {
        Set(entries(Self.key, now: now).keys)
    }

    /// Sessions judged on their requests alone, and counted, still waiting.
    public func pending(now: Date = Date()) -> Set<String> {
        Set(entries(Self.pendingKey, now: now).keys)
    }

    /// Judged for good: never read again, and no longer pending.
    public func record(_ sessionIds: [String], now: Date = Date()) {
        guard !sessionIds.isEmpty else { return }
        var kept = entries(Self.key, now: now)
        for id in sessionIds { kept[id] = now.timeIntervalSince1970 }
        defaults.set(kept, forKey: Self.key)
        var waiting = entries(Self.pendingKey, now: now)
        for id in sessionIds { waiting.removeValue(forKey: id) }
        defaults.set(waiting, forKey: Self.pendingKey)
    }

    /// Judged on requests alone this run: read again next run, counted once.
    public func recordPending(_ sessionIds: [String], now: Date = Date()) {
        guard !sessionIds.isEmpty else { return }
        var waiting = entries(Self.pendingKey, now: now)
        for id in sessionIds { waiting[id] = now.timeIntervalSince1970 }
        defaults.set(waiting, forKey: Self.pendingKey)
    }

    private func entries(_ key: String, now: Date) -> [String: Double] {
        let raw = defaults.dictionary(forKey: key) as? [String: Double] ?? [:]
        let cutoff = now.timeIntervalSince1970 - keepFor
        return raw.filter { $0.value >= cutoff }
    }
}

public extension DataCanary {

    /// The scheduled run: this Mac's sources, the ledger, `run`, `publish`.
    /// Blocking; call it off the main actor.
    @discardableResult
    static func runAndPublish(
        container: ModelContainer,
        sources: Sources = .machine(),
        ledger: DataCanaryLedger = DataCanaryLedger(),
        now: Date = Date()
    ) -> Report {
        let started = Date()
        let counted = ledger.pending(now: now)
        let report = run(container: container, sources: sources,
                         alreadyJudged: ledger.judged(now: now), now: now)
        ledger.record(report.settledSessions, now: now)
        ledger.recordPending(report.pendingSessions, now: now)
        publish(report, counted: counted, elapsed: Date().timeIntervalSince(started))
        return report
    }
}
