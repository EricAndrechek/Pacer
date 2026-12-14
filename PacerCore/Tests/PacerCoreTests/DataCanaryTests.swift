import Foundation
import SwiftData
import Testing
@testable import PacerCore
import PacerTestSandbox

// The data canary (#353): Claude Code's own session totals against Pacer's.
// Every fixture here is fictional: the Acme and Globex projects of a user
// called "someone".

private typealias Canary = SessionTotalsCanary
private typealias Kind = SessionTotalsCanary.TokenKind

private let now = Date(timeIntervalSince1970: 1_800_000_000)
private let start = now.addingTimeInterval(-3 * 3600)
private let saved = now.addingTimeInterval(-3600)

/// A healthy session's two sides: Claude Code saw 100k main-model output plus
/// its own Haiku housekeeping, and more cache reads and input than any
/// transcript holds, as real sessions do.
private func claude(
    output: Int64 = 100_000, haikuOutput: Int64 = 9_000,
    input: Int64 = 50_000, cacheRead: Int64 = 3_000_000, cacheCreation: Int64 = 200_000,
    startedAt: Date? = start, duration: TimeInterval? = saved.timeIntervalSince(start),
    sessionId: String = "11111111-aaaa-4bbb-8ccc-000000000001"
) -> ClaudeSessionTotals {
    ClaudeSessionTotals(
        sessionId: sessionId,
        inputTokens: input,
        outputTokens: output + haikuOutput,
        cacheReadTokens: cacheRead,
        cacheCreationTokens: cacheCreation,
        outputTokensByModel: ["claude-opus-5-5[1m]": output * 3 / 4,
                              "claude-sonnet-5-5": output - output * 3 / 4,
                              "claude-haiku-5-5": haikuOutput],
        startedAt: startedAt,
        duration: duration)
}

private func pacer(
    output: Int64 = 100_000, input: Int64 = 500, cacheRead: Int64 = 2_400_000,
    cache5m: Int64 = 150_000, cache1h: Int64 = 50_000,
    firstSeenAt: Date = start.addingTimeInterval(60),
    lastSeenAt: Date = saved.addingTimeInterval(-60),
    ccVersion: String? = "2.1.323"
) -> Canary.PacerTotals {
    Canary.PacerTotals(
        inputTokens: input, outputTokens: output, cacheReadTokens: cacheRead,
        cacheWriteTokens: cache5m + cache1h, firstSeenAt: firstSeenAt,
        lastSeenAt: lastSeenAt, ccVersion: ccVersion)
}

private let settled = Canary.TranscriptState(
    files: 3, newestModification: saved.addingTimeInterval(-30), filesBehind: 0, filesUnread: 0)

// MARK: - The comparison

@Suite("Data canary: the comparison")
struct DataCanaryComparisonTests {

    @Test("matching totals pass, Claude Code's own extra calls notwithstanding")
    func match() throws {
        let result = try #require(Canary.compare(claude: claude(), pacer: pacer()))
        #expect(result.matched)
        #expect(result.ratios[.output] == 1.0)
        // Its Haiku titles, uncached input and re-read cache are not Pacer's.
        #expect(result.ratios[.input]! > 1)
        #expect(result.ratios[.cacheRead]! > 1)
    }

    @Test("lost subagent output, the 09-23 defect, is an output mismatch above 2")
    func underCount() throws {
        // Claude Code counted 2.3× what the transcripts held.
        let result = try #require(Canary.compare(claude: claude(output: 230_000), pacer: pacer()))
        #expect(result.mismatches == [Canary.Mismatch(kind: .output, ratio: 2.3)])
        #expect(result.mismatches.first?.band == ">2")
    }

    @Test("output Claude Code spent off the record is allowed for, marker by marker")
    func untranscribedMainModelCalls() throws {
        // Sentry PACER-28's shape: 3.5% more main-model output than any
        // transcript holds. Ten recaps (500 each) and 2% explain it.
        let recaps = Canary.TranscriptEvidence(recaps: 10)
        #expect(try #require(Canary.compare(
            claude: claude(output: 103_500), pacer: pacer(), evidence: recaps)).matched)
        // With no marker in the window, the same 3.5% is unexplained.
        let bare = try #require(Canary.compare(claude: claude(output: 103_500), pacer: pacer()))
        #expect(bare.mismatches.map(\.kind) == [.output])
        #expect(bare.mismatches.first?.band == "1.02-1.1")

        // A compaction is allowed 10k: with 2%, one explains 11k over, not 13k.
        let one = Canary.TranscriptEvidence(compactions: 1)
        #expect(try #require(Canary.compare(
            claude: claude(output: 111_000), pacer: pacer(), evidence: one)).matched)
        #expect(!(try #require(Canary.compare(
            claude: claude(output: 113_000), pacer: pacer(), evidence: one)).matched))
        // In a small session one compaction is 30% over, and still explained.
        let small = try #require(Canary.compare(
            claude: claude(output: 39_000), pacer: pacer(output: 30_000), evidence: one))
        #expect(small.matched)
        #expect(small.ratios[.output] == 1.3)
    }

    @Test("a loss beyond what the markers explain is a mismatch at any size")
    func partialLoss() throws {
        // 20% lost with two recaps in the window: 2% + 1k explains 3k of 20k.
        let result = try #require(Canary.compare(
            claude: claude(output: 120_000), pacer: pacer(),
            evidence: Canary.TranscriptEvidence(recaps: 2)))
        #expect(result.mismatches == [Canary.Mismatch(kind: .output, ratio: 1.2)])
        #expect(result.mismatches.first?.band == "1.1-1.25")
        // One subagent's output in ten lost from a session near the minimum.
        let small = try #require(Canary.compare(claude: claude(output: 22_000), pacer: pacer(output: 20_000)))
        #expect(small.mismatches.map(\.kind) == [.output])
    }

    @Test("a session Claude Desktop wrote is allowed its calls that leave no line")
    func desktop() throws {
        // A Desktop session with every request present ran 9.5% over.
        let desktop = Canary.TranscriptEvidence(desktop: true)
        #expect(try #require(Canary.compare(
            claude: claude(output: 109_500), pacer: pacer(), evidence: desktop)).matched)
        #expect(!(try #require(Canary.compare(claude: claude(output: 109_500), pacer: pacer())).matched))
        #expect(!(try #require(Canary.compare(
            claude: claude(output: 113_000), pacer: pacer(), evidence: desktop)).matched))
    }

    @Test("main-model output with nothing in Pacer is a mismatch at any size, unless markers explain it")
    func nothingHeld() throws {
        // Below the 20k minimum, with nothing to explain it.
        let result = try #require(Canary.compare(claude: claude(output: 5_000), pacer: pacer(output: 0)))
        #expect(result.mismatches.map(\.kind) == [.output])
        #expect(result.mismatches.first?.ratio == .infinity)
        // A resume whose rows stayed under the old session id, then one
        // compaction: its output is explained, and the session too small.
        let compacted = Canary.TranscriptEvidence(compactions: 1)
        #expect(Canary.compare(claude: claude(output: 5_000), pacer: pacer(output: 0),
                               evidence: compacted) == nil)
        // More than the compaction explains.
        let more = try #require(Canary.compare(
            claude: claude(output: 12_000), pacer: pacer(output: 0), evidence: compacted))
        #expect(more.mismatches.map(\.kind) == [.output])
        // Haiku housekeeping alone is not main-model output.
        #expect(Canary.compare(claude: claude(output: 0, haikuOutput: 3_000), pacer: pacer(output: 0)) == nil)
    }

    @Test("every answered request needs a row; logged ones with no answer don't count")
    func requests() throws {
        let complete = Canary.TranscriptEvidence(
            answeredRequests: 400, missingRequests: 0, unansweredRequests: 7)
        let matched = try #require(Canary.compare(claude: claude(), pacer: pacer(), evidence: complete))
        #expect(matched.matched)
        #expect(matched.ratios[.requests] == 1)

        // One answered request without a row, in a session whose tokens agree.
        let lost = Canary.TranscriptEvidence(answeredRequests: 400, missingRequests: 1)
        let result = try #require(Canary.compare(claude: claude(), pacer: pacer(), evidence: lost))
        #expect(result.mismatches == [Canary.Mismatch(kind: .requests, ratio: 400.0 / 399.0)])

        // The store could not be asked: not judged, not reported lost.
        let unknown = Canary.TranscriptEvidence(answeredRequests: 400, missingRequests: nil)
        let unjudged = try #require(Canary.compare(claude: claude(), pacer: pacer(), evidence: unknown))
        #expect(unjudged.ratios[.requests] == nil)
        #expect(unjudged.matched)
    }

    @Test("requests are judged where the counters' span rules out tokens, and at any size")
    func requestsWithoutTokens() throws {
        let lost = Canary.TranscriptEvidence(answeredRequests: 12, missingRequests: 3)
        let result = try #require(Canary.compare(
            claude: claude(output: 1_000), pacer: pacer(output: 1_000), evidence: lost,
            judgeTokens: false))
        #expect(Set(result.ratios.keys) == [.requests])
        #expect(result.mismatches == [Canary.Mismatch(kind: .requests, ratio: 12.0 / 9.0)])
        // Nothing to judge on either side.
        #expect(Canary.compare(claude: claude(), pacer: pacer(), judgeTokens: false) == nil)
    }

    @Test("within the tolerance is a match, either way")
    func withinTolerance() throws {
        #expect(try #require(Canary.compare(claude: claude(output: 101_900), pacer: pacer())).matched)
        // Pacer 1.5% above Claude Code's total output, Haiku included.
        #expect(try #require(Canary.compare(
            claude: claude(output: 100_000, haikuOutput: 0), pacer: pacer(output: 101_500))).matched)
    }

    @Test("Pacer holding more output than Claude Code counted at all is a mismatch below 1")
    func overCount() throws {
        let result = try #require(Canary.compare(
            claude: claude(output: 100_000, haikuOutput: 1_000), pacer: pacer(output: 160_000)))
        #expect(result.mismatches.map(\.kind) == [.output])
        let ratio = try #require(result.mismatches.first?.ratio)
        #expect(abs(ratio - 101_000.0 / 160_000.0) < 1e-12)
        #expect(result.mismatches.first?.band == "0.5-0.9")
    }

    @Test("Pacer's own Haiku subagents do not read as an over-count")
    func pacerHaikuSubagents() throws {
        // Explore agents on Haiku: 20k of Pacer's output is Haiku, and Claude
        // Code's Haiku total (housekeeping plus those agents) is larger still.
        let result = try #require(Canary.compare(
            claude: claude(output: 100_000, haikuOutput: 60_000), pacer: pacer(output: 120_000)))
        #expect(result.matched)
    }

    @Test("Claude Code's Haiku housekeeping never reads as an under-count")
    func haikuExcluded() throws {
        let result = try #require(Canary.compare(
            claude: claude(haikuOutput: 2_000_000), pacer: pacer()))
        #expect(result.matched)
    }

    @Test("every other kind is judged below 1 only, per kind")
    func perKind() throws {
        // Pacer holds more cache writes than Claude Code wrote: counted twice.
        let doubled = try #require(Canary.compare(
            claude: claude(cacheCreation: 200_000), pacer: pacer(cache5m: 300_000, cache1h: 100_000)))
        #expect(doubled.mismatches == [Canary.Mismatch(kind: .cacheWrite, ratio: 0.5)])
        #expect(doubled.mismatches.first?.band == "0.5-0.9")

        // The 5-minute and 1-hour writes are summed against the one number.
        let split = try #require(Canary.compare(
            claude: claude(cacheCreation: 200_000), pacer: pacer(cache5m: 20_000, cache1h: 180_000)))
        #expect(split.ratios[.cacheWrite] == 1.0)
        #expect(split.matched)

        let reads = try #require(Canary.compare(
            claude: claude(cacheRead: 1_000_000), pacer: pacer(cacheRead: 2_400_000)))
        #expect(reads.mismatches.map(\.kind) == [.cacheRead])
        #expect(reads.mismatches.first?.band == "<0.5")

        let input = try #require(Canary.compare(claude: claude(input: 400), pacer: pacer(input: 500)))
        #expect(input.mismatches.map(\.kind) == [.input])

        // Above 1 is Claude Code's own calls, for these three.
        let above = try #require(Canary.compare(
            claude: claude(input: 5_000_000, cacheRead: 9_000_000, cacheCreation: 400_000), pacer: pacer()))
        #expect(above.matched)
    }

    @Test("below the minimum size, on both sides, a session is not judged")
    func belowMinimum() {
        #expect(Canary.compare(claude: claude(output: 19_000), pacer: pacer(output: 19_000)) == nil)
        // Either side reaching it is enough: a session Pacer nearly missed
        // whole is exactly the one to judge.
        #expect(Canary.compare(claude: claude(output: 19_000), pacer: pacer(output: 20_000)) != nil)
        #expect(Canary.compare(claude: claude(output: 25_000), pacer: pacer(output: 0)) != nil)
    }

    @Test("a session Pacer has no output for is infinitely under-counted")
    func nothingRecorded() throws {
        let result = try #require(Canary.compare(claude: claude(output: 50_000), pacer: pacer(output: 0)))
        #expect(result.mismatches.map(\.kind) == [.output])
        #expect(result.mismatches.first?.ratio == .infinity)
        #expect(result.mismatches.first?.band == ">2")
    }

    @Test("ratio bands")
    func bands() {
        #expect(Canary.ratioBand(0.2) == "<0.5")
        #expect(Canary.ratioBand(0.5) == "0.5-0.9")
        #expect(Canary.ratioBand(0.95) == "0.9-0.98")
        #expect(Canary.ratioBand(0.98) == "0.98-1.02")
        #expect(Canary.ratioBand(1.02) == "0.98-1.02")
        #expect(Canary.ratioBand(1.05) == "1.02-1.1")
        #expect(Canary.ratioBand(1.1) == "1.02-1.1")
        #expect(Canary.ratioBand(1.2) == "1.1-1.25")
        #expect(Canary.ratioBand(1.25) == "1.1-1.25")
        #expect(Canary.ratioBand(1.4) == "1.25-2")
        #expect(Canary.ratioBand(2) == "1.25-2")
        #expect(Canary.ratioBand(2.3) == ">2")
        #expect(Canary.ratioBand(.infinity) == ">2")
        #expect(Canary.ratio(0, 0) == 1)
    }
}

// MARK: - Finished and ingested

@Suite("Data canary: finished and ingested")
struct DataCanaryEligibilityTests {

    private func skip(
        _ c: ClaudeSessionTotals = claude(), _ p: Canary.PacerTotals? = pacer(),
        _ t: Canary.TranscriptState = settled
    ) -> Canary.SkipReason? {
        Canary.eligibility(claude: c, pacer: p, transcripts: t, now: now)
    }

    @Test("a session saved an hour ago, read to its end, inside the process, is judged")
    func eligible() {
        #expect(skip() == nil)
    }

    @Test("counters without a start or duration cannot be placed")
    func noTiming() {
        #expect(skip(claude(startedAt: nil)) == .noTiming)
        #expect(skip(claude(duration: nil)) == .noTiming)
    }

    @Test("an entry too old is history even when untimed: age is tested before timing (#509)")
    func ancientUntimed() {
        let weekAgo = now.addingTimeInterval(-8 * 86_400)
        #expect(skip(claude(startedAt: weekAgo, duration: nil), nil) == .tooOld)
        #expect(skip(claude(startedAt: nil, duration: nil), nil) == .noTiming)
    }

    @Test("a session Pacer has no rows for has nothing to place, and is judged as nothing")
    func noSession() {
        #expect(skip(claude(), nil) == nil)
        // Still only once the counters are final.
        let recent = claude(startedAt: now.addingTimeInterval(-600), duration: 300)
        #expect(skip(recent, nil) == .notFinished)
    }

    @Test("sessions that began or were saved before the lookback are history")
    func tooOld() {
        let weekAgo = now.addingTimeInterval(-8 * 86_400)
        #expect(skip(claude(), pacer(firstSeenAt: weekAgo)) == .tooOld)
        #expect(skip(claude(startedAt: weekAgo, duration: 3600),
                     pacer(firstSeenAt: weekAgo, lastSeenAt: weekAgo)) == .tooOld)
    }

    @Test("a resumed session whose first turn predates the process is not like for like")
    func beganBeforeProcess() {
        #expect(skip(claude(), pacer(firstSeenAt: start.addingTimeInterval(-3600))) == .beganBeforeProcess)
        // A minute's clock difference is not a resume.
        #expect(skip(claude(), pacer(firstSeenAt: start.addingTimeInterval(-60))) == nil)
    }

    @Test("a process that ran other work before the session holds that work too")
    func ranOtherWorkFirst() {
        #expect(skip(claude(), pacer(firstSeenAt: start.addingTimeInterval(45 * 60))) == .ranOtherWorkFirst)
        #expect(skip(claude(), pacer(firstSeenAt: start.addingTimeInterval(20 * 60))) == nil)
    }

    @Test("turns after the save are not in the counters")
    func turnsAfterSave() {
        #expect(skip(claude(), pacer(lastSeenAt: saved.addingTimeInterval(10 * 60))) == .turnsAfterSave)
    }

    @Test("not finished: saved, or a transcript written, within the quiet period")
    func notFinished() {
        let recent = now.addingTimeInterval(-5 * 60)
        #expect(skip(claude(duration: recent.timeIntervalSince(start)),
                     pacer(lastSeenAt: recent)) == .notFinished)
        var touched = settled
        touched.newestModification = recent
        #expect(skip(claude(), pacer(), touched) == .notFinished)
    }

    @Test("not ingested: a transcript Pacer has not read to its end, or at all")
    func notIngested() {
        var behind = settled
        behind.filesBehind = 1
        #expect(skip(claude(), pacer(), behind) == .notIngested)
        var unread = settled
        unread.filesUnread = 1
        #expect(skip(claude(), pacer(), unread) == .notIngested)
    }

    @Test("no transcript on disk: ingestion cannot be confirmed")
    func noTranscript() {
        #expect(skip(claude(), pacer(), Canary.TranscriptState()) == .noTranscript)
    }
}

// MARK: - Reading Claude Code's config

@Suite("Data canary: reading .claude.json")
struct DataCanaryConfigTests {

    static let fixture = """
    {
      "numStartups": 12,
      "oauthAccount": { "organizationUuid": "org-acme" },
      "projects": {
        "/Users/someone/Code/acme": {
          "allowedTools": [],
          "lastCost": 4.25,
          "lastSessionId": "11111111-aaaa-4bbb-8ccc-000000000001",
          "lastTotalInputTokens": 50000,
          "lastTotalOutputTokens": 109000,
          "lastTotalCacheCreationInputTokens": 200000,
          "lastTotalCacheReadInputTokens": 3000000,
          "lastTotalWebSearchRequests": 0,
          "lastModelUsage": {
            "claude-opus-5-5[1m]": { "inputTokens": 400, "outputTokens": 75000,
                                     "cacheReadInputTokens": 2500000,
                                     "cacheCreationInputTokens": 180000,
                                     "webSearchRequests": 0, "costUSD": 3.9 },
            "claude-sonnet-5-5": { "inputTokens": 100, "outputTokens": 25000,
                                   "cacheReadInputTokens": 500000,
                                   "cacheCreationInputTokens": 20000,
                                   "webSearchRequests": 0, "costUSD": 0.3 },
            "claude-haiku-5-5": { "inputTokens": 49500, "outputTokens": 9000,
                                  "cacheReadInputTokens": 0,
                                  "cacheCreationInputTokens": 0,
                                  "webSearchRequests": 0, "costUSD": 0.05 }
          },
          "lastStartTime": 1799989200000,
          "lastDuration": 7200000,
          "lastGracefulShutdown": true,
          "lastVersionBase": "2.1.323"
        },
        "/Users/someone/Code/globex": {
          "allowedTools": [],
          "hasTrustDialogAccepted": true
        },
        "/Users/someone/Code/acme-tools": {
          "lastSessionId": "22222222-aaaa-4bbb-8ccc-000000000002",
          "lastTotalInputTokens": 10,
          "lastTotalOutputTokens": 20,
          "lastTotalCacheCreationInputTokens": 30,
          "lastTotalCacheReadInputTokens": 40
        }
      }
    }
    """

    @Test("each project's latest session, with its per-model output and its span")
    func parse() throws {
        let parsed = ClaudeSessionTotalsReader.parse(Data(Self.fixture.utf8))
            .sorted { $0.sessionId < $1.sessionId }
        #expect(parsed.count == 2)
        let acme = try #require(parsed.first)
        #expect(acme.sessionId == "11111111-aaaa-4bbb-8ccc-000000000001")
        #expect(acme.inputTokens == 50_000)
        #expect(acme.outputTokens == 109_000)
        #expect(acme.cacheReadTokens == 3_000_000)
        #expect(acme.cacheCreationTokens == 200_000)
        #expect(acme.outputTokensByModel["claude-opus-5-5[1m]"] == 75_000)
        #expect(acme.outputTokensExcludingSmallModel == 100_000)
        #expect(acme.startedAt == Date(timeIntervalSince1970: 1_799_989_200))
        #expect(acme.duration == 7200)
        #expect(acme.savedAt == Date(timeIntervalSince1970: 1_799_996_400))
        #expect(acme.webSearchRequestsByModel.count == 3)
        #expect(acme.webSearchRequestsExcludingSmallModel == 0)

        // No model usage and no timing: still read, judged as `noTiming` later.
        let tools = parsed[1]
        #expect(tools.outputTokensByModel.isEmpty)
        #expect(tools.outputTokensExcludingSmallModel == 20)
        // Silent on where its searches ran.
        #expect(tools.webSearchRequestsExcludingSmallModel == nil)
        #expect(tools.startedAt == nil && tools.savedAt == nil)
    }

    @Test("not JSON, or no projects, gives nothing")
    func garbage() {
        #expect(ClaudeSessionTotalsReader.parse(Data("{\"projects\": ".utf8)).isEmpty)
        #expect(ClaudeSessionTotalsReader.parse(Data("{}".utf8)).isEmpty)
        #expect(ClaudeSessionTotalsReader.parse(Data("[]".utf8)).isEmpty)
    }

    @Test("the home config for the home layout, and each pinned root's own")
    func configFiles() throws {
        let home = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: home) }
        let fm = FileManager.default
        let dotClaude = home.appendingPathComponent(".claude")
        let profile = home.appendingPathComponent(".claude-swap-backup/sessions/acme")
        for dir in [dotClaude, profile] {
            try fm.createDirectory(at: dir.appendingPathComponent("projects"),
                                   withIntermediateDirectories: true)
        }
        try Data(Self.fixture.utf8).write(to: home.appendingPathComponent(".claude.json"))
        try Data(Self.fixture.utf8).write(to: profile.appendingPathComponent(".claude.json"))

        let resolver = ClaudePathResolver(environment: [:], homeDirectory: home)
        let roots = try resolver.resolve() + resolver.resolveAdditional([profile])
        let files = ClaudeSessionTotalsReader.configFiles(
            roots: roots, homeLayout: true, homeDirectory: home)
        #expect(files.map(\.lastPathComponent) == [".claude.json", ".claude.json"])
        #expect(files.map { $0.deletingLastPathComponent().canonicalPathURL } ==
                [home.canonicalPathURL, profile.canonicalPathURL])

        // `CLAUDE_CONFIG_DIR` is exclusive: the home config is not one of them.
        let pinned = ClaudeSessionTotalsReader.configFiles(
            roots: resolver.resolveAdditional([profile]), homeLayout: false, homeDirectory: home)
        #expect(pinned.map { $0.deletingLastPathComponent().canonicalPathURL } == [profile.canonicalPathURL])
    }
}

// MARK: - A whole run

@Suite("Data canary: a run against a store and transcripts", .serialized)
struct DataCanaryRunTests {

    private struct Fixture {
        let home: URL
        let projects: URL
        let container: ModelContainer
        var sources: DataCanary.Sources {
            let resolver = ClaudePathResolver(environment: [:], homeDirectory: home)
            let roots = (try? resolver.resolve()) ?? []
            return DataCanary.Sources(
                configFiles: ClaudeSessionTotalsReader.configFiles(
                    roots: roots, homeLayout: true, homeDirectory: home),
                roots: roots)
        }
    }

    private static let healthy = "11111111-aaaa-4bbb-8ccc-000000000001"
    private static let lossy = "33333333-aaaa-4bbb-8ccc-000000000003"
    private static let unread = "44444444-aaaa-4bbb-8ccc-000000000004"

    /// Three finished sessions: one healthy, one whose subagent output went
    /// missing (filed under a worktree's folder, not the project's), one with
    /// a subagent transcript Pacer has not read to its end.
    private func makeFixture() throws -> Fixture {
        let fm = FileManager.default
        let home = try makeTempDirectory()
        let projects = home.appendingPathComponent(".claude/projects")
        let acme = projects.appendingPathComponent("-Users-someone-Code-acme")
        let worktree = projects.appendingPathComponent("-Users-someone-Code-acme--worktrees-feature")
        try fm.createDirectory(at: acme, withIntermediateDirectories: true)
        try fm.createDirectory(at: worktree.appendingPathComponent("\(Self.lossy)/subagents"),
                               withIntermediateDirectories: true)
        try fm.createDirectory(at: acme.appendingPathComponent("\(Self.unread)/subagents"),
                               withIntermediateDirectories: true)

        let container = try ModelContainer(
            for: SessionInfo.self, JSONLFileCursor.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)

        func transcript(_ url: URL, bytes: Int, cursor: Int64?) throws {
            try Data(repeating: 0x0a, count: bytes).write(to: url)
            try fm.setAttributes([.modificationDate: saved.addingTimeInterval(-120)],
                                 ofItemAtPath: url.path)
            if let cursor {
                context.insert(JSONLFileCursor(path: url.standardizedFileURL.path,
                                               byteOffset: cursor, lastSeenMtime: saved))
            }
        }
        try transcript(acme.appendingPathComponent("\(Self.healthy).jsonl"), bytes: 400, cursor: 400)
        try transcript(worktree.appendingPathComponent("\(Self.lossy).jsonl"), bytes: 300, cursor: 300)
        try transcript(worktree.appendingPathComponent("\(Self.lossy)/subagents/agent-a1.jsonl"),
                       bytes: 200, cursor: 200)
        try transcript(acme.appendingPathComponent("\(Self.unread).jsonl"), bytes: 300, cursor: 300)
        try transcript(acme.appendingPathComponent("\(Self.unread)/subagents/agent-b2.jsonl"),
                       bytes: 200, cursor: 120)

        for id in [Self.healthy, Self.lossy, Self.unread] {
            let p = pacer()
            context.insert(SessionInfo(
                sessionId: id, firstSeenAt: p.firstSeenAt, lastSeenAt: p.lastSeenAt,
                projectPath: "/Users/someone/Code/acme", ccVersion: "2.1.323",
                cumulativeInputTokens: p.inputTokens, cumulativeOutputTokens: p.outputTokens,
                cumulativeCacheReadTokens: p.cacheReadTokens,
                cumulativeCacheCreation5mTokens: p.cacheWriteTokens, cumulativeCacheCreation1hTokens: 0))
        }
        try context.save()

        let startMs = Int(start.timeIntervalSince1970 * 1000)
        let durationMs = Int(saved.timeIntervalSince(start) * 1000)
        func entry(_ id: String, output: Int) -> String {
            """
            {"lastSessionId": "\(id)", "lastTotalInputTokens": 50000,
             "lastTotalOutputTokens": \(output + 9000),
             "lastTotalCacheCreationInputTokens": 200000, "lastTotalCacheReadInputTokens": 3000000,
             "lastModelUsage": {"claude-opus-5-5": {"outputTokens": \(output)},
                                "claude-haiku-5-5": {"outputTokens": 9000}},
             "lastStartTime": \(startMs), "lastDuration": \(durationMs)}
            """
        }
        let config = """
        {"projects": {
          "/Users/someone/Code/acme": \(entry(Self.healthy, output: 100_000)),
          "/Users/someone/Code/acme-feature": \(entry(Self.lossy, output: 230_000)),
          "/Users/someone/Code/acme-api": \(entry(Self.unread, output: 100_000)),
          "/Users/someone/Code/globex": {"lastSessionId": "55555555-aaaa-4bbb-8ccc-000000000005",
            "lastTotalInputTokens": 0, "lastTotalOutputTokens": 0,
            "lastTotalCacheCreationInputTokens": 0, "lastTotalCacheReadInputTokens": 0,
            "lastStartTime": \(startMs), "lastDuration": \(durationMs)}
        }}
        """
        try Data(config.utf8).write(to: home.appendingPathComponent(".claude.json"))
        return Fixture(home: home, projects: projects, container: container)
    }

    @Test("judges what is finished and read, finds the lost output, skips the rest")
    func run() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }

        let report = DataCanary.run(container: fixture.container, sources: fixture.sources, now: now)
        #expect(report.configFiles == 1)
        #expect(report.sessions == 4)
        #expect(report.transcriptSessions == 3)
        #expect(report.checked.map(\.sessionId) == [Self.healthy, Self.lossy])
        #expect(report.checked.first?.comparison.matched == true)
        #expect(report.mismatched.map(\.sessionId) == [Self.lossy])
        #expect(report.mismatched.first?.comparison.mismatches.map(\.band) == [">2"])
        #expect(report.skipped == [.notIngested: 1, .noSession: 1])
    }

    @Test("a run reads at most its byte budget, always at least one session; the rest wait")
    func budget() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let holder = TestDefaults(prefix: "dataCanary")
        defer { holder.cleanup() }
        let defaults = holder.defaults
        let ledger = DataCanaryLedger(defaults: defaults)
        let tight = DataCanary.Policy(maxBytesPerRun: 1)

        let report = DataCanary.run(container: fixture.container, sources: fixture.sources,
                                    alreadyJudged: ledger.judged(now: now), now: now, policy: tight)
        #expect(report.checked.map(\.sessionId) == [Self.healthy])
        #expect(report.bytesRead == 400)
        #expect(report.skipped[.overBudget] == 1)
        ledger.record(report.checked.map(\.sessionId) + report.unjudgeable, now: now)

        // The deferred one is judged the next day; the first is not read again.
        let next = DataCanary.run(container: fixture.container, sources: fixture.sources,
                                  alreadyJudged: ledger.judged(now: now), now: now, policy: tight)
        #expect(next.checked.map(\.sessionId) == [Self.lossy])
        #expect(next.alreadyJudged == 1)
    }

    @Test("a session read and found unjudgeable is recorded, so it is not read again")
    func unjudgeableRecorded() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let holder = TestDefaults(prefix: "dataCanary")
        defer { holder.cleanup() }
        let defaults = holder.defaults
        let ledger = DataCanaryLedger(defaults: defaults)
        // Too small to judge on tokens, and no requests in these transcripts.
        let strict = DataCanary.Policy(minimumOutputTokens: 10_000_000)

        let first = DataCanary.run(container: fixture.container, sources: fixture.sources,
                                   alreadyJudged: ledger.judged(now: now), now: now, policy: strict)
        #expect(first.checked.isEmpty)
        #expect(first.unjudgeable == [Self.healthy, Self.lossy])
        #expect(first.skipped[.tooSmall] == 2)
        ledger.record(first.checked.map(\.sessionId) + first.unjudgeable, now: now)
        let second = DataCanary.run(container: fixture.container, sources: fixture.sources,
                                    alreadyJudged: ledger.judged(now: now), now: now, policy: strict)
        #expect(second.alreadyJudged == 2)
        #expect(second.bytesRead == 0)
    }

    @Test("an ancient untimed config entry counts as too old, not as missing timing (#509)")
    func ancientUntimedRun() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let ancientMs = Int(now.addingTimeInterval(-30 * 86_400).timeIntervalSince1970 * 1000)
        let config = """
        {"projects": {"/Users/someone/Code/old": {"lastSessionId": "77777777-aaaa-4bbb-8ccc-000000000007",
          "lastTotalInputTokens": 1, "lastTotalOutputTokens": 1,
          "lastTotalCacheCreationInputTokens": 1, "lastTotalCacheReadInputTokens": 1,
          "lastStartTime": \(ancientMs)}}}
        """
        try Data(config.utf8).write(to: fixture.home.appendingPathComponent(".claude.json"))
        let report = DataCanary.run(container: fixture.container, sources: fixture.sources, now: now)
        #expect(report.skipped[.tooOld] == 1)
        #expect(report.skipped[.noTiming] == nil)
    }

    @Test("a session judged once is not judged again")
    func ledger() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let holder = TestDefaults(prefix: "dataCanary")
        defer { holder.cleanup() }
        let defaults = holder.defaults
        let ledger = DataCanaryLedger(defaults: defaults)

        let first = DataCanary.runAndPublish(container: fixture.container, sources: fixture.sources,
                                             ledger: ledger, now: now)
        #expect(first.checked.count == 2)
        let second = DataCanary.runAndPublish(container: fixture.container, sources: fixture.sources,
                                              ledger: ledger, now: now.addingTimeInterval(3600))
        #expect(second.checked.isEmpty)
        #expect(second.alreadyJudged == 2)

        // Forgotten once past the lookback, when the run would skip it anyway.
        #expect(ledger.judged(now: now.addingTimeInterval(9 * 86_400)).isEmpty)
    }
}

// MARK: - What it reports

@Suite("Data canary: reporting")
struct DataCanaryReportingTests {

    private func checked(_ id: String, version: String?, _ mismatches: [Canary.Mismatch]) -> DataCanary.CheckedSession {
        DataCanary.CheckedSession(
            sessionId: id, ccVersion: version,
            comparison: Canary.Comparison(ratios: [.output: mismatches.first?.ratio ?? 1],
                                          mismatches: mismatches))
    }

    @Test("one problem per kind and band per run, with only the kind, band and version")
    func problems() {
        var report = DataCanary.Report()
        report.configFiles = 1
        report.checked = [
            checked("aaaaaaaa-1", version: "2.1.306", [.init(kind: .output, ratio: 2.3)]),
            checked("bbbbbbbb-2", version: "2.1.306", [.init(kind: .output, ratio: 6.8)]),
            checked("cccccccc-3", version: "2.1.306", [.init(kind: .output, ratio: 1.05),
                                                       .init(kind: .cacheRead, ratio: 0.4)]),
            checked("dddddddd-4", version: "2.1.323", []),
        ]
        let problems = DataCanary.problems(report)
        #expect(problems.count == 3)
        #expect(problems.first == [
            "canary.kind": .string("output"),
            "canary.ratio_band": .string(">2"),
            "canary.cc_version": .string("2.1.306"),
        ])
        #expect(problems.allSatisfy { Set($0.keys) == ["canary.kind", "canary.ratio_band", "canary.cc_version"] })
    }

    @Test("a run with no readable config still reports what it judged from transcripts")
    func noConfig() {
        var report = DataCanary.Report()
        #expect(!DataCanary.reports(report))
        report.checked = [checked("aaaaaaaa-1", version: "2.1.346", [.init(kind: .requests, ratio: 2)])]
        #expect(DataCanary.reports(report))
        #expect(DataCanary.problems(report).count == 1)
        report.checked = []
        report.configFiles = 1
        #expect(DataCanary.reports(report))
    }

    @Test("a version that is not plain dotted digits is sent as other")
    func versions() {
        #expect(DataCanary.enumerableVersion("2.1.323") == "2.1.323")
        #expect(DataCanary.enumerableVersion(nil) == "unknown")
        #expect(DataCanary.enumerableVersion("2.1.323-someone") == "other")
        #expect(DataCanary.enumerableVersion("/Users/someone") == "other")
    }

    @Test("the log names a session by its id's first eight characters")
    func logLine() {
        let line = DataCanary.logLine(checked(
            "11111111-aaaa-4bbb-8ccc-000000000001", version: "2.1.306",
            [.init(kind: .output, ratio: 2.3)]))
        #expect(line.hasPrefix("session 11111111 cc 2.1.306 counters config: "))
        #expect(!line.contains("aaaa-4bbb"))
        #expect(line.contains("MISMATCH output 2.300 (>2)"))
    }
}

private func makeTempDirectory() throws -> URL {
    let url = TestSandbox.root
        .appendingPathComponent("pacer-canary-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

// MARK: - What the transcripts say

@Suite("Data canary: the transcripts' own evidence")
struct DataCanaryTranscriptEvidenceTests {

    private static let id = "66666666-aaaa-4bbb-8ccc-000000000006"

    private static func request(_ ref: String, at ts: String, session: String = id) -> String {
        #"{"type":"api-request","sessionId":"\#(session)","id":"\#(ref)","timestamp":"\#(ts)","querySource":"repl_main_thread","params":{"model":"claude-opus-5-5"}}"#
    }

    private static func answer(_ ref: String, message: String, at ts: String,
                               model: String = "claude-opus-5-5", stop: String? = "end_turn",
                               entrypoint: String = "cli") -> String {
        let stopJSON = stop.map { "\"\($0)\"" } ?? "null"
        return #"{"type":"assistant","timestamp":"\#(ts)","requestId":"r-\#(message)","requestRef":"\#(ref)","sessionId":"\#(id)","entrypoint":"\#(entrypoint)","message":{"id":"m-\#(message)","model":"\#(model)","stop_reason":\#(stopJSON),"usage":{"input_tokens":1,"output_tokens":5}}}"#
    }

    private static func marker(_ subtype: String, at ts: String) -> String {
        #"{"type":"system","subtype":"\#(subtype)","timestamp":"\#(ts)","sessionId":"\#(id)","content":"x"}"#
    }

    @Test("answered requests by dedup key, unanswered ones, and markers in the window only")
    func reader() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let sub = dir.appendingPathComponent("agent-a1.jsonl")
        let lines = [
            Self.request("q1", at: "2026-11-20T10:00:00.000Z"),
            // Streamed: two copies of one answer, one request.
            Self.answer("q1", message: "A", at: "2026-11-20T10:00:01.000Z", stop: nil),
            Self.answer("q1", message: "A", at: "2026-11-20T10:00:02.000Z"),
            Self.request("q2", at: "2026-11-20T10:01:00.000Z"),
            // Answered only by an API error: not a request Pacer could hold.
            Self.answer("q2", message: "E", at: "2026-11-20T10:01:01.000Z", model: "<synthetic>"),
            Self.request("q3", at: "2026-11-20T10:02:00.000Z"),   // never answered
            // Another session's log line, carried in by a resume.
            Self.request("q9", at: "2026-11-20T10:02:30.000Z", session: "77777777-aaaa-4bbb-8ccc-000000000007"),
            Self.marker("away_summary", at: "2026-11-20T10:05:00.000Z"),
            Self.marker("compact_boundary", at: "2026-11-20T10:06:00.000Z"),
            Self.marker("away_summary", at: "2026-11-20T23:00:00.000Z"),   // after the window
            // Text that only mentions the keys is escaped, so it can't match.
            #"{"type":"user","timestamp":"2026-11-20T10:07:00.000Z","message":{"role":"user","content":"{\"type\":\"api-request\",\"requestRef\":\"q7\"}"}}"#,
            "{not json",
        ].joined(separator: "\n") + "\n"
            // A line still being written: left out, as the scanner leaves it.
            + Self.answer("q4", message: "P", at: "2026-11-20T10:08:00.000Z").prefix(40)
        try lines.write(to: main, atomically: true, encoding: .utf8)
        try ([Self.request("q5", at: "2026-11-20T10:03:00.000Z"),
              Self.answer("q5", message: "S", at: "2026-11-20T10:03:05.000Z", model: "claude-sonnet-5-5")]
            .joined(separator: "\n") + "\n").write(to: sub, atomically: true, encoding: .utf8)

        let from = try #require(JSONLLineParser.parseTimestampForImport("2026-11-20T09:00:00.000Z"))
        let to = try #require(JSONLLineParser.parseTimestampForImport("2026-11-20T12:00:00.000Z"))
        let window = from...to
        let scan = TranscriptEvidenceReader.read(files: [main, sub], sessionId: Self.id, window: window)
        #expect(scan.answered == ["q1": "m-A:r-A", "q5": "m-S:r-S"])
        #expect(scan.answeredKeys == ["m-A:r-A", "m-S:r-S"])
        #expect(scan.logged == ["q1", "q2", "q3", "q5"])
        #expect(scan.unanswered == 2)                  // q2 (error only) and q3
        #expect(scan.recaps == 1)
        #expect(scan.compactions == 1)
        #expect(!scan.desktop)

        let desktop = dir.appendingPathComponent("desktop.jsonl")
        try (Self.answer("q6", message: "D", at: "2026-11-20T10:00:00.000Z", entrypoint: "claude-desktop") + "\n")
            .write(to: desktop, atomically: true, encoding: .utf8)
        #expect(TranscriptEvidenceReader.read(files: [desktop], sessionId: Self.id, window: nil).desktop)
    }

    @Test("lines split across chunks arrive whole; an over-long line is skipped, not buffered")
    func lines() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("lines.jsonl")
        let long = String(repeating: "x", count: 50)
        try ["a", "bcdefghijklmnop", long, "q", "", "rs"].joined(separator: "\n").appending("\n")
            .write(to: url, atomically: true, encoding: .utf8)
        var seen: [String] = []
        TranscriptEvidenceReader.forEachLine(of: url, maxLineBytes: 20, chunkBytes: 7) {
            seen.append(String(decoding: $0, as: UTF8.self))
        }
        #expect(seen == ["a", "bcdefghijklmnop", "q", "rs"])
        // Only the first 20 bytes: "a", "bcdefghijklmnop", and a partial line.
        seen = []
        TranscriptEvidenceReader.forEachLine(of: url, upTo: 20, chunkBytes: 7) {
            seen.append(String(decoding: $0, as: UTF8.self))
        }
        #expect(seen == ["a", "bcdefghijklmnop"])
    }

    @Test("reads only what the cursor was checked against, and leaves a session that grew unjudged")
    func resumedWhileRead() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("\(Self.id).jsonl")
        let t = "2026-11-20T10:00:00.000Z"
        let checked = Data(([Self.request("q1", at: t), Self.answer("q1", message: "A", at: t)]
            .joined(separator: "\n") + "\n").utf8)
        try checked.write(to: url)
        let found = try #require(try? url.resourceValues(forKeys: [.contentModificationDateKey])
            .contentModificationDate)
        let file = DataCanary.TranscriptFile(path: url.path, size: Int64(checked.count), modified: found)

        // Resumed after the check: a new answered request Pacer has not read.
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data((Self.request("q2", at: t) + "\n"
            + Self.answer("q2", message: "B", at: t) + "\n").utf8))
        try handle.close()
        try FileManager.default.setAttributes([.modificationDate: found.addingTimeInterval(5)],
                                              ofItemAtPath: url.path)

        let bounded = TranscriptEvidenceReader.read(
            [.init(url: url, upTo: file.size)], sessionId: Self.id, window: nil)
        #expect(bounded.answeredKeys == ["m-A:r-A"])

        let container = try ModelContainer(
            for: TokenSample.self, configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let gathered = DataCanary.gatherEvidence(
            sessionId: Self.id, files: [file], config: claude(), now: now, policy: .standard,
            context: ModelContext(container))
        #expect(gathered == nil)
        #expect(!DataCanary.unchanged(file))
    }

    /// A fork's transcript: its own copy of the parent's turns, a marker
    /// naming the parent, and an inherited counter set that reads as 1.15x.
    private func forkRun(derivedLine: String?) throws -> (DataCanary.Report, SessionTotalsCanary.TranscriptEvidence?) {
        let fm = FileManager.default
        let home = try makeTempDirectory()
        defer { try? fm.removeItem(at: home) }
        let acme = home.appendingPathComponent(".claude/projects/-Users-someone-Code-acme")
        try fm.createDirectory(at: acme, withIntermediateDirectories: true)
        let container = try ModelContainer(
            for: SessionInfo.self, JSONLFileCursor.self, TokenSample.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let t = f.string(from: start.addingTimeInterval(600))
        var lines = [Self.request("q1", at: t), Self.answer("q1", message: "A", at: t)]
        if let derivedLine { lines.insert(derivedLine, at: 0) }
        let main = acme.appendingPathComponent("\(Self.id).jsonl")
        let data = Data((lines.joined(separator: "\n") + "\n").utf8)
        try data.write(to: main)
        try fm.setAttributes([.modificationDate: saved.addingTimeInterval(-120)], ofItemAtPath: main.path)
        context.insert(JSONLFileCursor(path: main.standardizedFileURL.path,
                                       byteOffset: Int64(data.count), lastSeenMtime: saved))
        context.insert(TokenSample(
            sampledAt: start.addingTimeInterval(600), date: "2026-01-15", model: "claude-opus-5-5",
            inputTokens: 1, outputTokens: 5, cacheReadTokens: 0,
            cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, dedupKey: "m-A:r-A", sessionId: Self.id))
        // Pacer holds the fork's 100k; Claude Code's counters hold parent + fork, 115k.
        let p = pacer(output: 100_000)
        context.insert(SessionInfo(
            sessionId: Self.id, firstSeenAt: p.firstSeenAt, lastSeenAt: p.lastSeenAt,
            projectPath: "/Users/someone/Code/acme", ccVersion: "2.1.334",
            cumulativeInputTokens: p.inputTokens, cumulativeOutputTokens: p.outputTokens,
            cumulativeCacheReadTokens: p.cacheReadTokens,
            cumulativeCacheCreation5mTokens: p.cacheWriteTokens, cumulativeCacheCreation1hTokens: 0))
        try context.save()
        let config = """
        {"projects": {"/Users/someone/Code/acme": {"lastSessionId": "\(Self.id)",
          "lastTotalInputTokens": 50000, "lastTotalOutputTokens": 124000,
          "lastTotalCacheCreationInputTokens": 200000, "lastTotalCacheReadInputTokens": 3000000,
          "lastModelUsage": {"claude-opus-5-5": {"outputTokens": 115000},
                             "claude-haiku-5-5": {"outputTokens": 9000}},
          "lastStartTime": \(Int(start.timeIntervalSince1970 * 1000)),
          "lastDuration": \(Int(saved.timeIntervalSince(start) * 1000))}}}
        """
        try Data(config.utf8).write(to: home.appendingPathComponent(".claude.json"))
        let roots = try ClaudePathResolver(environment: [:], homeDirectory: home).resolve()
        let sources = DataCanary.Sources(
            configFiles: ClaudeSessionTotalsReader.configFiles(roots: roots, homeLayout: true,
                                                               homeDirectory: home),
            roots: roots)
        let report = DataCanary.run(container: container, sources: sources, now: now)
        return (report, report.checked.first?.evidence)
    }

    private static let parent = "99999999-aaaa-4bbb-8ccc-000000000009"
    private static func derivedFrom(_ ids: [String], via: String = "fork") -> String {
        let list = ids.map { #"{"type":"x","id":"\#($0)","via":"\#(via)"}"# }.joined(separator: ",")
        return #"{"type":"derived-from","v":1,"sessionId":"\#(id)","sessions":[\#(list)]}"#
    }

    @Test("a fork's inherited counters: requests judged, tokens skipped, no output mismatch (#509)")
    func fork() throws {
        let (report, evidence) = try forkRun(derivedLine: Self.derivedFrom([Self.id, Self.parent]))
        #expect(evidence?.derived == true)
        let session = try #require(report.checked.first)
        #expect(Set(session.comparison.ratios.keys) == [.requests])
        #expect(session.comparison.matched)
    }

    @Test("the same numbers in a session that is not a fork still flag as output")
    func notAFork() throws {
        for line in [nil, Self.derivedFrom([Self.id])] {
            let (report, evidence) = try forkRun(derivedLine: line)
            #expect(evidence?.derived == false)
            let session = try #require(report.checked.first)
            #expect(session.comparison.mismatches.map(\.kind) == [.output])
        }
    }

    @Test("only a fork marks derived: a self-only list or another via naming another id does not")
    func derivedOnlyForFork() {
        func derived(_ line: String, main: Bool = true) -> Bool {
            var scan = TranscriptEvidenceReader.Scan()
            TranscriptEvidenceReader.take(Data(line.utf8), sessionId: Self.id, main: main, into: &scan)
            return scan.derived
        }
        #expect(derived(Self.derivedFrom([Self.parent])))
        #expect(!derived(Self.derivedFrom([Self.id])))
        for via in ["resume", "compact", "subprocess", "launch", "something-new"] {
            #expect(!derived(Self.derivedFrom([Self.parent], via: via)), "via \(via)")
        }
        // A subagent file's lineage is not the session's.
        #expect(!derived(Self.derivedFrom([Self.parent]), main: false))
    }

    @Test("a subagent file's fork line does not mark the session derived when read")
    func subagentFork() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let sub = dir.appendingPathComponent("agent-a1.jsonl")
        try Data((Self.derivedFrom([Self.parent]) + "\n").utf8).write(to: sub)
        try Data("\n".utf8).write(to: main)
        #expect(!TranscriptEvidenceReader.read(files: [main, sub], sessionId: Self.id, window: nil).derived)
        try Data((Self.derivedFrom([Self.parent]) + "\n").utf8).write(to: main)
        #expect(TranscriptEvidenceReader.read(files: [main, sub], sessionId: Self.id, window: nil).derived)
    }

    @Test("a derived-from line that is malformed marks nothing")
    func malformedDerived() {
        var scan = TranscriptEvidenceReader.Scan()
        for line in [#"{"type":"derived-from","sessions":"x"}"#, #"{"type":"derived-from"}"#,
                     #"{"type":"derived-from","sessions":[{"id":"","via":"fork"}]}"#,
                     "{\"type\":\"derived-from\""] {
            TranscriptEvidenceReader.take(Data(line.utf8), sessionId: Self.id, into: &scan)
        }
        #expect(!scan.derived)
    }

    @Test("a run finds an answered request with no row, where the span rules out tokens")
    func run() throws {
        let fm = FileManager.default
        let home = try makeTempDirectory()
        defer { try? fm.removeItem(at: home) }
        let acme = home.appendingPathComponent(".claude/projects/-Users-someone-Code-acme")
        let subagents = acme.appendingPathComponent("\(Self.id)/subagents")
        try fm.createDirectory(at: subagents, withIntermediateDirectories: true)

        let container = try ModelContainer(
            for: SessionInfo.self, JSONLFileCursor.self, TokenSample.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)

        func iso(_ date: Date) -> String {
            let f = ISO8601DateFormatter()
            f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            return f.string(from: date)
        }
        let t = iso(start.addingTimeInterval(600))
        let main = acme.appendingPathComponent("\(Self.id).jsonl")
        let sub = subagents.appendingPathComponent("agent-a1.jsonl")
        let files: [(URL, [String])] = [
            (main, [Self.request("q1", at: t), Self.answer("q1", message: "A", at: t),
                    Self.request("q2", at: t), Self.answer("q2", message: "B", at: t),
                    Self.request("q3", at: t)]),
            (sub, [Self.request("q4", at: t), Self.answer("q4", message: "C", at: t)]),
        ]
        for (url, lines) in files {
            let data = Data((lines.joined(separator: "\n") + "\n").utf8)
            try data.write(to: url)
            try fm.setAttributes([.modificationDate: saved.addingTimeInterval(-120)], ofItemAtPath: url.path)
            context.insert(JSONLFileCursor(path: url.standardizedFileURL.path,
                                           byteOffset: Int64(data.count), lastSeenMtime: saved))
        }
        // Pacer holds A and C; B is the one lost.
        for (key, out) in [("m-A:r-A", 5), ("m-C:r-C", 5)] {
            context.insert(TokenSample(
                sampledAt: start.addingTimeInterval(600), date: "2026-01-15", model: "claude-opus-5-5",
                inputTokens: 1, outputTokens: Int64(out), cacheReadTokens: 0,
                cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, dedupKey: key, sessionId: Self.id))
        }
        // The session began before the process that saved the counters (a
        // resume): tokens can't be compared, requests still can.
        let p = pacer(firstSeenAt: start.addingTimeInterval(-3600))
        context.insert(SessionInfo(
            sessionId: Self.id, firstSeenAt: p.firstSeenAt, lastSeenAt: p.lastSeenAt,
            projectPath: "/Users/someone/Code/acme", ccVersion: "2.1.330",
            cumulativeInputTokens: p.inputTokens, cumulativeOutputTokens: p.outputTokens,
            cumulativeCacheReadTokens: p.cacheReadTokens,
            cumulativeCacheCreation5mTokens: p.cacheWriteTokens, cumulativeCacheCreation1hTokens: 0))
        try context.save()

        let config = """
        {"projects": {"/Users/someone/Code/acme": {"lastSessionId": "\(Self.id)",
          "lastTotalInputTokens": 50000, "lastTotalOutputTokens": 109000,
          "lastTotalCacheCreationInputTokens": 200000, "lastTotalCacheReadInputTokens": 3000000,
          "lastModelUsage": {"claude-opus-5-5": {"outputTokens": 100000},
                             "claude-haiku-5-5": {"outputTokens": 9000}},
          "lastStartTime": \(Int(start.timeIntervalSince1970 * 1000)),
          "lastDuration": \(Int(saved.timeIntervalSince(start) * 1000))}}}
        """
        try Data(config.utf8).write(to: home.appendingPathComponent(".claude.json"))
        let resolver = ClaudePathResolver(environment: [:], homeDirectory: home)
        let roots = try resolver.resolve()
        let sources = DataCanary.Sources(
            configFiles: ClaudeSessionTotalsReader.configFiles(roots: roots, homeLayout: true,
                                                               homeDirectory: home),
            roots: roots)

        let report = DataCanary.run(container: container, sources: sources, now: now)
        let session = try #require(report.checked.first)
        #expect(report.checked.count == 1)
        #expect(Set(session.comparison.ratios.keys) == [.requests])
        #expect(session.comparison.mismatches == [Canary.Mismatch(kind: .requests, ratio: 1.5)])
        #expect(session.evidence.answeredRequests == 3)
        #expect(session.evidence.missingRequests == 1)
        #expect(session.evidence.unansweredRequests == 1)
        #expect(DataCanary.logLine(session).contains("(requests 3 answered, 1 missing, 1 unanswered)"))
    }
}

// MARK: - Web searches (#648)

@Suite("Data canary: WebSearch's own requests")
struct DataCanaryWebSearchTests {

    /// 112k of main-model output against Pacer's 100k: 12k over, 2k of it
    /// inside the tolerance.
    private func counters(searches: [String: Int64]) -> ClaudeSessionTotals {
        ClaudeSessionTotals(
            sessionId: "11111111-aaaa-4bbb-8ccc-000000000001", inputTokens: 50_000,
            outputTokens: 121_000, cacheReadTokens: 3_000_000, cacheCreationTokens: 200_000,
            outputTokensByModel: ["claude-opus-5-5": 112_000, "claude-haiku-5-5": 9_000],
            webSearchRequestsByModel: searches,
            startedAt: start, duration: saved.timeIntervalSince(start))
    }

    @Test("searches run on Claude Code's small model are allowed nothing: their output is left out already")
    func smallModel() {
        let evidence = Canary.TranscriptEvidence(webSearches: 3)
        let claude = counters(searches: ["claude-opus-5-5": 0, "claude-haiku-5-5": 3])
        #expect(Canary.countedWebSearches(claude: claude, evidence: evidence) == 0)
        #expect(Canary.compare(claude: claude, pacer: pacer(), evidence: evidence)?
            .mismatches.map(\.kind) == [.output])
    }

    @Test("searches run on a model the check counts are allowed 5k each")
    func countedModel() {
        #expect(Canary.Policy.standard.webSearchOutputAllowance == 5_000)
        let evidence = Canary.TranscriptEvidence(webSearches: 3)
        // A setup whose small model is not a Haiku: its searches land on a
        // model the like-for-like output counts.
        let three = counters(searches: ["claude-sonnet-5-5": 3, "claude-haiku-5-5": 0])
        #expect(Canary.countedWebSearches(claude: three, evidence: evidence) == 3)
        #expect(Canary.compare(claude: three, pacer: pacer(), evidence: evidence)?.matched == true)
        // One search explains 5k of the 10k past the tolerance, not all of it.
        let one = counters(searches: ["claude-sonnet-5-5": 1])
        #expect(Canary.compare(claude: one, pacer: pacer(), evidence: evidence)?
            .mismatches.map(\.kind) == [.output])
    }

    @Test("counters silent on where their searches ran: every search the transcripts report is allowed")
    func silentCounters() {
        let claude = counters(searches: [:])
        #expect(Canary.countedWebSearches(claude: claude, evidence: .init(webSearches: 3)) == 3)
        #expect(Canary.compare(claude: claude, pacer: pacer(), evidence: .init(webSearches: 3))?.matched == true)
        #expect(Canary.compare(claude: claude, pacer: pacer(), evidence: .init(webSearches: 1))?.matched == false)
    }
}

// MARK: - Counters in the session's own transcript (#648)

private func iso(_ date: Date) -> String {
    let f = ISO8601DateFormatter()
    f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return f.string(from: date)
}

/// A `cost-state` line as Claude Code 2.1.3xx writes it at a clean exit.
private func costStateLine(
    session: String, output: Int64, haikuOutput: Int64 = 9_000, searches: Int64 = 0,
    startedAt: Date = start, duration: TimeInterval = 2 * 3600
) -> String {
    let startMs = Int64(startedAt.timeIntervalSince1970 * 1000)
    let durationMs = Int64(duration * 1000)
    return #"{"type":"cost-state","sessionId":"\#(session)","totalCostUSD":1.5,"totalAPIDuration":1000,"totalDuration":\#(durationMs),"startTime":\#(startMs),"modelUsage":{"claude-opus-5-5":{"inputTokens":500,"outputTokens":\#(output),"thinkingTokens":0,"cacheReadInputTokens":3000000,"cacheCreationInputTokens":200000,"cacheCreationEphemeral5mInputTokens":150000,"cacheCreationEphemeral1hInputTokens":50000,"webSearchRequests":0,"costUSD":1.4},"claude-haiku-5-5":{"inputTokens":49500,"outputTokens":\#(haikuOutput),"thinkingTokens":0,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"webSearchRequests":\#(searches),"costUSD":0.1}},"hasUnknownModelCost":false}"#
}

private func requestLine(_ ref: String, session: String, at: Date) -> String {
    #"{"type":"api-request","sessionId":"\#(session)","id":"\#(ref)","timestamp":"\#(iso(at))","querySource":"repl_main_thread"}"#
}

private func answerLine(_ ref: String, message: String, session: String, at: Date,
                        output: Int64 = 5, stop: String? = "end_turn") -> String {
    let stopJSON = stop.map { "\"\($0)\"" } ?? "null"
    return #"{"type":"assistant","timestamp":"\#(iso(at))","requestId":"r-\#(message)","requestRef":"\#(ref)","sessionId":"\#(session)","message":{"id":"m-\#(message)","model":"claude-opus-5-5","stop_reason":\#(stopJSON),"usage":{"input_tokens":1,"output_tokens":\#(output)}}}"#
}

/// A WebSearch tool's result line: the searches its side request ran.
private func searchLine(session: String, at: Date, count: Int) -> String {
    #"{"type":"user","timestamp":"\#(iso(at))","sessionId":"\#(session)","toolUseResult":{"query":"acme","results":[],"durationSeconds":1.5,"searchCount":\#(count)},"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"found"}]}}"#
}

@Suite("Data canary: counters in the session's own transcript")
struct DataCanaryTranscriptCountersTests {

    private static let id = "88888888-aaaa-4bbb-8ccc-000000000008"

    @Test("a cost-state line's counters: summed per model, with their searches, saved when the transcript says")
    func costState() throws {
        let line = costStateLine(session: Self.id, output: 75_000, haikuOutput: 9_000, searches: 4,
                                 duration: 5 * 3600)
        let fields = try #require(try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any])
        let placed = start.addingTimeInterval(30 * 3600)
        let claude = try #require(ClaudeSessionTotals(costState: fields, sessionId: Self.id, savedAt: placed))
        #expect(claude.inputTokens == 50_000)
        #expect(claude.outputTokens == 84_000)
        #expect(claude.cacheReadTokens == 3_000_000)
        #expect(claude.cacheCreationTokens == 200_000)
        #expect(claude.outputTokensExcludingSmallModel == 75_000)
        #expect(claude.webSearchRequestsExcludingSmallModel == 0)
        #expect(claude.startedAt == start)
        #expect(claude.duration == TimeInterval(5 * 3600))
        // A resumed session's duration is its processes' run time, not the
        // time since it began: the save time placed from the transcript wins.
        #expect(claude.savedAt == placed)
        #expect(ClaudeSessionTotals(costState: fields, sessionId: Self.id, savedAt: nil)?.savedAt
                == start.addingTimeInterval(5 * 3600))
        #expect(ClaudeSessionTotals(costState: ["type": "cost-state"], sessionId: Self.id, savedAt: nil) == nil)
    }

    @Test("the main transcript's last cost-state, placed at its newest line before; turns after it noted")
    func reader() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let sub = dir.appendingPathComponent("agent-a1.jsonl")
        let t1 = start.addingTimeInterval(600), t2 = start.addingTimeInterval(900)
        var lines = [
            requestLine("q1", session: Self.id, at: t1),
            // Streamed: the finished copy carries the real output (rule 7).
            answerLine("q1", message: "A", session: Self.id, at: t1, output: 100, stop: nil),
            answerLine("q1", message: "A", session: Self.id, at: t1, output: 40_000),
            searchLine(session: Self.id, at: t2, count: 2),
            costStateLine(session: Self.id, output: 40_000, searches: 2),
            // A resume carried another session's counters in: not this one's.
            costStateLine(session: "77777777-aaaa-4bbb-8ccc-000000000007", output: 1),
        ]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        // A subagent's file never holds the session's counters.
        try (costStateLine(session: Self.id, output: 2) + "\n").write(to: sub, atomically: true, encoding: .utf8)

        let scan = TranscriptEvidenceReader.read(files: [main, sub], sessionId: Self.id, window: nil)
        let counters = try #require(scan.counters)
        #expect(counters.outputTokensExcludingSmallModel == 40_000)
        #expect(counters.savedAt == t2)
        #expect(!scan.turnsAfterCounters)
        #expect(scan.transcribedOutput == 40_000)
        #expect(scan.webSearches == 2)

        // Resumed: a turn after the counters, which they do not hold.
        lines.append(answerLine("q2", message: "B", session: Self.id, at: t2.addingTimeInterval(60)))
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let resumed = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(resumed.turnsAfterCounters)
        #expect(resumed.transcribedOutput == 40_005)

        // Exited again: the newer counters, nothing after them.
        lines.append(costStateLine(session: Self.id, output: 40_005))
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let exited = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(exited.counters?.outputTokensExcludingSmallModel == 40_005)
        #expect(exited.counters?.savedAt == t2.addingTimeInterval(60))
        #expect(!exited.turnsAfterCounters)
    }

    @Test("a session resumed from another folder: the latest save of its main transcripts, in any order")
    func twoFolders() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let fm = FileManager.default
        let acme = dir.appendingPathComponent("-Users-someone-Code-acme")
        let worktree = dir.appendingPathComponent("-Users-someone-Code-acme--worktrees-feature")
        for folder in [acme, worktree] { try fm.createDirectory(at: folder, withIntermediateDirectories: true) }
        let first = acme.appendingPathComponent("\(Self.id).jsonl")
        let second = worktree.appendingPathComponent("\(Self.id).jsonl")
        let t1 = start.addingTimeInterval(600), t2 = start.addingTimeInterval(7200)
        try ([answerLine("q1", message: "A", session: Self.id, at: t1),
              costStateLine(session: Self.id, output: 10_000)].joined(separator: "\n") + "\n")
            .write(to: first, atomically: true, encoding: .utf8)
        let resumed = [answerLine("q2", message: "B", session: Self.id, at: t2)]
        try (resumed.joined(separator: "\n") + "\n").write(to: second, atomically: true, encoding: .utf8)

        // Resumed in the other folder and still going: turns after the save.
        for order in [[first, second], [second, first]] {
            let scan = TranscriptEvidenceReader.read(files: order, sessionId: Self.id, window: nil)
            #expect(scan.counters?.savedAt == t1)
            #expect(scan.turnsAfterCounters)
        }
        // Exited there too: its save is the later one, whichever is read first.
        try ((resumed + [costStateLine(session: Self.id, output: 20_000)]).joined(separator: "\n") + "\n")
            .write(to: second, atomically: true, encoding: .utf8)
        for order in [[first, second], [second, first]] {
            let scan = TranscriptEvidenceReader.read(files: order, sessionId: Self.id, window: nil)
            #expect(scan.counters?.outputTokensExcludingSmallModel == 20_000)
            #expect(scan.counters?.savedAt == t2)
            #expect(!scan.turnsAfterCounters)
        }
    }

    @Test("web searches from WebSearch results only, in the window; requests answered since a cutoff")
    func searchesAndCutoff() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let early = start.addingTimeInterval(-86_400), late = start.addingTimeInterval(600)
        let lines = [
            searchLine(session: Self.id, at: early, count: 1),
            searchLine(session: Self.id, at: late, count: 3),
            // Another tool's result: its `toolUseResult` is a string.
            #"{"type":"user","timestamp":"\#(iso(late))","toolUseResult":"Error: no such file","message":{"role":"user","content":"x"}}"#,
            // Text that only mentions the key is escaped, so it can't match.
            #"{"type":"user","timestamp":"\#(iso(late))","message":{"role":"user","content":"{\"searchCount\":9}"}}"#,
            answerLine("q1", message: "A", session: Self.id, at: early),
            answerLine("q2", message: "B", session: Self.id, at: late),
        ]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let scan = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id,
                                                 window: start...start.addingTimeInterval(3600))
        #expect(scan.webSearches == 3)
        #expect(scan.markers(in: nil).webSearches == 4)
        #expect(scan.answeredKeys == ["m-A:r-A", "m-B:r-B"])
        #expect(scan.answeredKeys(since: start) == ["m-B:r-B"])
    }

    @Test("counters that hold less output than the transcripts are not judged on tokens")
    func countersShort() {
        let counted = claude()   // 109k on every model
        #expect(Canary.countersSkip(claude: counted, evidence: .init(transcribedOutput: 100_000)) == nil)
        #expect(Canary.countersSkip(claude: counted, evidence: .init(transcribedOutput: 111_000)) == nil)
        #expect(Canary.countersSkip(claude: counted, evidence: .init(transcribedOutput: 150_000)) == .countersShort)
    }

    @Test("counters short in any kind are not judged: input, cache reads and cache writes too")
    func countersShortInAnyKind() {
        let counted = claude()   // 50k input, 3M cache reads, 200k cache writes
        let base = Canary.TranscriptEvidence(
            transcribedOutput: 100_000, transcribedInput: 500, transcribedCacheRead: 2_400_000,
            transcribedCacheWrite: 200_000)
        #expect(Canary.countersSkip(claude: counted, evidence: base) == nil)
        var input = base; input.transcribedInput = 60_000
        var cacheRead = base; cacheRead.transcribedCacheRead = 3_100_000
        var cacheWrite = base; cacheWrite.transcribedCacheWrite = 210_000
        for short in [input, cacheRead, cacheWrite] {
            #expect(Canary.countersSkip(claude: counted, evidence: short) == .countersShort)
        }
        // Within the tolerance is not short.
        var close = base; close.transcribedCacheWrite = 203_000
        #expect(Canary.countersSkip(claude: counted, evidence: close) == nil)
    }

    /// An answered request's usage line with every kind of token.
    private static func usageLine(_ ref: String, message: String, at: Date, output: Int64,
                                  input: Int64, cacheRead: Int64, cacheWrite: Int64,
                                  split: (Int64, Int64)?, stop: String? = "end_turn") -> String {
        let stopJSON = stop.map { "\"\($0)\"" } ?? "null"
        let splitJSON = split.map {
            #","cache_creation":{"ephemeral_5m_input_tokens":\#($0.0),"ephemeral_1h_input_tokens":\#($0.1)}"#
        } ?? ""
        return #"{"type":"assistant","timestamp":"\#(iso(at))","requestId":"r-\#(message)","requestRef":"\#(ref)","sessionId":"\#(id)","message":{"id":"m-\#(message)","model":"claude-opus-5-5","stop_reason":\#(stopJSON),"usage":{"input_tokens":\#(input),"output_tokens":\#(output),"cache_read_input_tokens":\#(cacheRead),"cache_creation_input_tokens":\#(cacheWrite)\#(splitJSON)}}}"#
    }

    @Test("each answered request's tokens once, each kind at its fullest copy; cache writes as Pacer splits them")
    func transcribedKinds() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let t1 = start.addingTimeInterval(600)
        let lines = [
            requestLine("q1", session: Self.id, at: t1),
            // Streamed: the first copy's output is a snapshot; the rest is set.
            Self.usageLine("q1", message: "A", at: t1, output: 3, input: 6, cacheRead: 1_000_000,
                           cacheWrite: 40_000, split: (30_000, 10_000), stop: nil),
            Self.usageLine("q1", message: "A", at: t1, output: 25_000, input: 6, cacheRead: 1_000_000,
                           cacheWrite: 40_000, split: (30_000, 10_000)),
            // An older line: the summed write only.
            Self.usageLine("q2", message: "B", at: t1, output: 15_000, input: 4, cacheRead: 500_000,
                           cacheWrite: 7_000, split: nil),
            // A resume's replay of the same request in another line: once.
            Self.usageLine("q2", message: "B", at: t1, output: 15_000, input: 4, cacheRead: 500_000,
                           cacheWrite: 7_000, split: nil),
        ]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let scan = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(scan.transcribed == TranscriptEvidenceReader.Tokens(
            input: 10, output: 40_000, cacheRead: 1_500_000, cacheWrite: 47_000))
        #expect(scan.transcribedOutput == 40_000)
    }

    @Test("a killed stretch short on cache reads alone is skipped, not reported as Pacer counting twice")
    func killedStretchShortOnCacheReads() throws {
        let fm = FileManager.default
        let home = try makeTempDirectory()
        defer { try? fm.removeItem(at: home) }
        let acme = home.appendingPathComponent(".claude/projects/-Users-someone-Code-acme")
        try fm.createDirectory(at: acme, withIntermediateDirectories: true)
        let turn = start.addingTimeInterval(600)
        // Two requests; the second ran in a process killed before it saved,
        // and a resume's clean exit saved counters without it. Its output
        // and cache writes are inside the tolerance; its cache reads are 6%.
        let startMs = Int64(start.timeIntervalSince1970 * 1000)
        let lines = [
            requestLine("q1", session: Self.id, at: turn),
            Self.usageLine("q1", message: "K1", at: turn, output: 98_500, input: 4, cacheRead: 1_880_000,
                           cacheWrite: 190_000, split: (190_000, 0)),
            requestLine("q2", session: Self.id, at: turn),
            Self.usageLine("q2", message: "K2", at: turn, output: 1_500, input: 2, cacheRead: 120_000,
                           cacheWrite: 2_000, split: (2_000, 0)),
            #"{"type":"cost-state","sessionId":"\#(Self.id)","totalDuration":7200000,"startTime":\#(startMs),"modelUsage":{"claude-opus-5-5":{"inputTokens":50000,"outputTokens":98500,"cacheReadInputTokens":1880000,"cacheCreationInputTokens":190000,"webSearchRequests":0}}}"#,
        ]
        let url = acme.appendingPathComponent("\(Self.id).jsonl")
        let data = Data((lines.joined(separator: "\n") + "\n").utf8)
        try data.write(to: url)
        try fm.setAttributes([.modificationDate: saved.addingTimeInterval(-120)], ofItemAtPath: url.path)

        let container = try ModelContainer(
            for: SessionInfo.self, JSONLFileCursor.self, TokenSample.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)
        context.insert(JSONLFileCursor(path: url.standardizedFileURL.path,
                                       byteOffset: Int64(data.count), lastSeenMtime: saved))
        for key in ["m-K1:r-K1", "m-K2:r-K2"] {
            context.insert(TokenSample(
                sampledAt: turn, date: "2027-01-15", model: "claude-opus-5-5",
                inputTokens: 1, outputTokens: 5, cacheReadTokens: 0,
                cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, dedupKey: key, sessionId: Self.id))
        }
        // Pacer holds both requests, as the transcripts do.
        context.insert(SessionInfo(
            sessionId: Self.id, firstSeenAt: turn, lastSeenAt: turn,
            projectPath: "/Users/someone/Code/acme", ccVersion: "2.1.346",
            cumulativeInputTokens: 6, cumulativeOutputTokens: 100_000,
            cumulativeCacheReadTokens: 2_000_000,
            cumulativeCacheCreation5mTokens: 192_000, cumulativeCacheCreation1hTokens: 0))
        try context.save()
        let roots = try ClaudePathResolver(environment: [:], homeDirectory: home).resolve()

        let report = DataCanary.run(container: container,
                                    sources: DataCanary.Sources(configFiles: [], roots: roots), now: now)
        let session = try #require(report.checked.first)
        #expect(session.tokenSkip == .countersShort)
        #expect(session.settled)
        #expect(session.evidence.transcribedCacheRead == 2_000_000)
        #expect(Set(session.comparison.ratios.keys) == [.requests])
        #expect(report.mismatched.isEmpty)

        // Judged on tokens, the same session reads as cache reads counted twice.
        let counters = try #require(TranscriptEvidenceReader.read(
            files: [url], sessionId: Self.id, window: nil).counters)
        let pacer = Canary.PacerTotals(inputTokens: 6, outputTokens: 100_000, cacheReadTokens: 2_000_000,
                                       cacheWriteTokens: 192_000, firstSeenAt: turn, lastSeenAt: turn)
        let judged = try #require(Canary.compare(claude: counters, pacer: pacer, evidence: session.evidence))
        #expect(judged.mismatches.map(\.kind) == [.cacheRead])
        #expect(judged.mismatches.first?.band == "0.9-0.98")
    }

    @Test("counters, usage and search counts too large to add saturate instead of trapping")
    func hugeValues() throws {
        let huge: Int64 = 9_000_000_000_000_000_000   // over half of Int64.max
        func model(_ name: String) -> String {
            #""\#(name)":{"inputTokens":\#(huge),"outputTokens":\#(huge),"cacheReadInputTokens":\#(huge),"cacheCreationInputTokens":\#(huge),"webSearchRequests":\#(huge)}"#
        }
        let costState = #"{"type":"cost-state","sessionId":"\#(Self.id)","startTime":1,"totalDuration":1,"modelUsage":{"#
            + [model("claude-opus-5-5"), model("claude-sonnet-5-5"), model("claude-haiku-5-5"),
               model("claude-haiku-4-5")].joined(separator: ",") + "}}"
        let fields = try #require(try JSONSerialization.jsonObject(with: Data(costState.utf8)) as? [String: Any])
        let counters = try #require(ClaudeSessionTotals(costState: fields, sessionId: Self.id, savedAt: nil))
        #expect(counters.inputTokens == .max)
        #expect(counters.outputTokens == .max)
        #expect(counters.cacheReadTokens == .max)
        #expect(counters.cacheCreationTokens == .max)
        #expect(counters.webSearchRequestsExcludingSmallModel == .max)
        #expect(counters.outputTokensExcludingSmallModel == 0)

        // A config whose small-model output is larger than its total.
        let config = """
        {"projects": {"/Users/someone/Code/acme": {"lastSessionId": "\(Self.id)",
          "lastTotalInputTokens": 1, "lastTotalOutputTokens": -\(huge),
          "lastTotalCacheCreationInputTokens": 1, "lastTotalCacheReadInputTokens": 1,
          "lastModelUsage": {"claude-haiku-5-5": {"outputTokens": \(huge)},
                             "claude-haiku-4-5": {"outputTokens": \(huge)}}}}}
        """
        let entry = try #require(ClaudeSessionTotalsReader.parse(Data(config.utf8)).first)
        #expect(entry.outputTokensExcludingSmallModel == 0)

        // A transcript's usage lines and WebSearch results.
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let t1 = start.addingTimeInterval(600)
        let lines = [
            Self.usageLine("q1", message: "A", at: t1, output: huge, input: huge, cacheRead: huge,
                           cacheWrite: 0, split: (huge, huge)),
            Self.usageLine("q2", message: "B", at: t1, output: huge, input: huge, cacheRead: huge,
                           cacheWrite: huge, split: nil),
            searchLine(session: Self.id, at: t1, count: .max),
            searchLine(session: Self.id, at: t1, count: .max),
        ]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let scan = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(scan.transcribed == TranscriptEvidenceReader.Tokens(
            input: .max, output: .max, cacheRead: .max, cacheWrite: .max))
        #expect(scan.webSearches == .max)

        // And the comparison takes them as they are.
        let evidence = Canary.TranscriptEvidence(transcribedOutput: .max, transcribedInput: .max,
                                                 transcribedCacheRead: .max, transcribedCacheWrite: .max)
        #expect(Canary.countersSkip(claude: claude(), evidence: evidence) == .countersShort)
        let pacerHuge = Canary.PacerTotals(inputTokens: .max, outputTokens: .max, cacheReadTokens: .max,
                                           cacheWriteTokens: .max, firstSeenAt: start, lastSeenAt: saved)
        #expect(Canary.compare(claude: counters, pacer: pacerHuge) != nil)
        let negative = ClaudeSessionTotals(sessionId: Self.id, inputTokens: 0, outputTokens: .min,
                                           cacheReadTokens: 0, cacheCreationTokens: 0,
                                           outputTokensByModel: ["claude-opus-5-5": .min])
        #expect(Canary.compare(claude: negative, pacer: pacerHuge) != nil)
    }

    @Test("a usage line whose tool input holds the markers' bytes is a usage line, not a marker")
    func markerBytesInToolInput() throws {
        let dir = try makeTempDirectory()
        defer { try? FileManager.default.removeItem(at: dir) }
        let main = dir.appendingPathComponent("\(Self.id).jsonl")
        let t1 = start.addingTimeInterval(600), t2 = start.addingTimeInterval(900)
        // A tool's input is an object: its keys are as unescaped as the line's.
        let toolUse = #"{"type":"assistant","timestamp":"\#(iso(t1))","requestId":"r-T","requestRef":"qT","sessionId":"\#(Self.id)","message":{"id":"m-T","model":"claude-opus-5-5","stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"mcp__acme__note","input":{"entry":{"type":"cost-state","searchCount":3,"entrypoint":"claude-desktop","modelUsage":{"claude-opus-5-5":{"outputTokens":1}}}}}],"usage":{"input_tokens":1,"output_tokens":700}}}"#
        var lines = [requestLine("qT", session: Self.id, at: t1), toolUse]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let scan = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(scan.answered == ["qT": "m-T:r-T"])
        #expect(scan.unanswered == 0)
        #expect(scan.transcribedOutput == 700)
        #expect(scan.counters == nil)
        #expect(scan.markers(in: nil).webSearches == 0)
        #expect(!scan.desktop)

        // The real ones after it are still read as markers.
        lines += [searchLine(session: Self.id, at: t2, count: 2), costStateLine(session: Self.id, output: 700)]
        try (lines.joined(separator: "\n") + "\n").write(to: main, atomically: true, encoding: .utf8)
        let again = TranscriptEvidenceReader.read(files: [main], sessionId: Self.id, window: nil)
        #expect(again.answered.count == 1)
        #expect(again.webSearches == 2)
        #expect(again.counters?.outputTokensExcludingSmallModel == 700)
        #expect(again.counters?.savedAt == t2)
        #expect(!again.turnsAfterCounters)
    }
}

// MARK: - Sessions found by their transcripts (#648)

@Suite("Data canary: sessions found by their transcripts", .serialized)
struct DataCanaryRecentSessionTests {

    private static let fresh = "a1111111-aaaa-4bbb-8ccc-000000000001"     // counters in its transcript
    private static let longLived = "a2222222-aaaa-4bbb-8ccc-000000000002" // resumed for weeks
    private static let bare = "a3333333-aaaa-4bbb-8ccc-000000000003"      // no counters anywhere
    private static let goneOn = "a4444444-aaaa-4bbb-8ccc-000000000004"    // turns after its counters
    private static let short = "a5555555-aaaa-4bbb-8ccc-000000000005"     // counters miss a killed process

    private struct Fixture {
        let home: URL
        let container: ModelContainer
        let sources: DataCanary.Sources
    }

    /// Five finished sessions no config names but the long-lived one, whose
    /// config entry dates it 15 days back.
    private func makeFixture() throws -> Fixture {
        let fm = FileManager.default
        let home = try makeTempDirectory()
        let acme = home.appendingPathComponent(".claude/projects/-Users-someone-Code-acme")
        try fm.createDirectory(at: acme, withIntermediateDirectories: true)
        let container = try ModelContainer(
            for: SessionInfo.self, JSONLFileCursor.self, TokenSample.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        let context = ModelContext(container)

        let turn = start.addingTimeInterval(600)
        let weeksAgo = now.addingTimeInterval(-20 * 86_400)
        func session(_ id: String, _ lines: [String], output: Int64, first: Date = turn,
                     last: Date = turn, rows: [(key: String, at: Date)]) throws {
            let url = acme.appendingPathComponent("\(id).jsonl")
            let data = Data((lines.joined(separator: "\n") + "\n").utf8)
            try data.write(to: url)
            try fm.setAttributes([.modificationDate: saved.addingTimeInterval(-120)], ofItemAtPath: url.path)
            context.insert(JSONLFileCursor(path: url.standardizedFileURL.path,
                                           byteOffset: Int64(data.count), lastSeenMtime: saved))
            for row in rows {
                context.insert(TokenSample(
                    sampledAt: row.at, date: "2027-01-15", model: "claude-opus-5-5",
                    inputTokens: 1, outputTokens: 5, cacheReadTokens: 0,
                    cacheCreation5mTokens: 0, cacheCreation1hTokens: 0, dedupKey: row.key, sessionId: id))
            }
            let p = pacer(output: output, firstSeenAt: first, lastSeenAt: last)
            context.insert(SessionInfo(
                sessionId: id, firstSeenAt: p.firstSeenAt, lastSeenAt: p.lastSeenAt,
                projectPath: "/Users/someone/Code/acme", ccVersion: "2.1.346",
                cumulativeInputTokens: p.inputTokens, cumulativeOutputTokens: p.outputTokens,
                cumulativeCacheReadTokens: p.cacheReadTokens,
                cumulativeCacheCreation5mTokens: p.cacheWriteTokens, cumulativeCacheCreation1hTokens: 0))
        }

        try session(Self.fresh, [
            requestLine("q1", session: Self.fresh, at: turn),
            answerLine("q1", message: "F1", session: Self.fresh, at: turn),
            costStateLine(session: Self.fresh, output: 100_000),
        ], output: 100_000, rows: [("m-F1:r-F1", turn)])

        // Its first turn 20 days ago, one this morning; Pacer lost the old
        // one long ago (history, not judged) and holds the new one.
        try session(Self.longLived, [
            answerLine("q1", message: "L1", session: Self.longLived, at: weeksAgo),
            answerLine("q2", message: "L2", session: Self.longLived, at: turn),
            costStateLine(session: Self.longLived, output: 100_000, startedAt: weeksAgo,
                          duration: 5 * 86_400),
        ], output: 100_000, first: weeksAgo, rows: [("m-L2:r-L2", turn)])

        try session(Self.bare, [
            requestLine("q1", session: Self.bare, at: turn),
            answerLine("q1", message: "B1", session: Self.bare, at: turn),
        ], output: 100_000, rows: [("m-B1:r-B1", turn)])

        try session(Self.goneOn, [
            answerLine("q1", message: "G1", session: Self.goneOn, at: turn),
            costStateLine(session: Self.goneOn, output: 50_000),
            answerLine("q2", message: "G2", session: Self.goneOn, at: turn, output: 50_000),
        ], output: 100_000, rows: [("m-G1:r-G1", turn), ("m-G2:r-G2", turn)])

        // Counted 30k; the transcripts hold 90k: a process killed before it
        // saved its counters, then a resume. Every kind would read below 1.
        try session(Self.short, [
            answerLine("q1", message: "S1", session: Self.short, at: turn, output: 60_000),
            answerLine("q2", message: "S2", session: Self.short, at: turn, output: 30_000),
            costStateLine(session: Self.short, output: 30_000, haikuOutput: 0),
        ], output: 90_000, rows: [("m-S1:r-S1", turn), ("m-S2:r-S2", turn)])
        try context.save()

        // The config's entry for the long-lived session: saved, by start plus
        // its processes' run time, 15 days ago, so on its own it is history.
        let config = """
        {"projects": {"/Users/someone/Code/acme": {"lastSessionId": "\(Self.longLived)",
          "lastTotalInputTokens": 50000, "lastTotalOutputTokens": 109000,
          "lastTotalCacheCreationInputTokens": 200000, "lastTotalCacheReadInputTokens": 3000000,
          "lastModelUsage": {"claude-opus-5-5": {"outputTokens": 100000, "webSearchRequests": 0},
                             "claude-haiku-5-5": {"outputTokens": 9000, "webSearchRequests": 0}},
          "lastStartTime": \(Int(weeksAgo.timeIntervalSince1970 * 1000)),
          "lastDuration": \(5 * 86_400 * 1000)}}}
        """
        try Data(config.utf8).write(to: home.appendingPathComponent(".claude.json"))
        let roots = try ClaudePathResolver(environment: [:], homeDirectory: home).resolve()
        let sources = DataCanary.Sources(
            configFiles: ClaudeSessionTotalsReader.configFiles(roots: roots, homeLayout: true,
                                                               homeDirectory: home),
            roots: roots)
        return Fixture(home: home, container: container, sources: sources)
    }

    @Test("every session written within the lookback is judged, counters or not")
    func run() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let report = DataCanary.run(container: fixture.container, sources: fixture.sources, now: now)
        #expect(report.sessions == 5)
        #expect(report.transcriptSessions == 5)
        #expect(report.skipped.isEmpty)
        let checked = Dictionary(uniqueKeysWithValues: report.checked.map { ($0.sessionId, $0) })
        #expect(checked.count == 5)
        #expect(report.mismatched.isEmpty)

        // Counters from its own transcript: judged on tokens too.
        let fresh = try #require(checked[Self.fresh])
        #expect(fresh.counters == .transcript)
        #expect(fresh.comparison.ratios[.output] != nil)
        #expect(fresh.comparison.ratios[.requests] == 1)

        // Weeks old: its recent requests only, no tokens.
        let longLived = try #require(checked[Self.longLived])
        #expect(longLived.counters == .transcript)
        #expect(Set(longLived.comparison.ratios.keys) == [.requests])
        #expect(longLived.evidence.answeredRequests == 1)
        #expect(longLived.evidence.missingRequests == 0)

        let bare = try #require(checked[Self.bare])
        #expect(bare.counters == .absent)
        #expect(Set(bare.comparison.ratios.keys) == [.requests])

        for id in [Self.goneOn, Self.short] {
            let session = try #require(checked[id])
            #expect(Set(session.comparison.ratios.keys) == [.requests], "\(id.prefix(8))")
        }
        #expect(DataCanary.logLine(fresh).contains("counters transcript"))
        #expect(DataCanary.summaryLine(report).contains("5 session(s) (5 written within the lookback)"))
    }

    @Test("a session only an old config entry names is still history")
    func configOnly() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        // Its transcript last written 10 days ago.
        let url = fixture.sources.roots[0].projectsDirectory
            .appendingPathComponent("-Users-someone-Code-acme/\(Self.longLived).jsonl")
        try FileManager.default.setAttributes([.modificationDate: now.addingTimeInterval(-10 * 86_400)],
                                              ofItemAtPath: url.path)
        let report = DataCanary.run(container: fixture.container, sources: fixture.sources, now: now)
        #expect(report.transcriptSessions == 4)
        #expect(report.skipped == [.tooOld: 1])
        #expect(!report.checked.map(\.sessionId).contains(Self.longLived))
    }

    @Test("a long-lived session's request lost within the lookback is a mismatch")
    func recentLoss() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let context = ModelContext(fixture.container)
        let lost: String? = "m-L2:r-L2"
        try context.delete(model: TokenSample.self, where: #Predicate<TokenSample> { $0.dedupKey == lost })
        try context.save()
        let report = DataCanary.run(container: fixture.container, sources: fixture.sources, now: now)
        #expect(report.mismatched.map(\.sessionId) == [Self.longLived])
        #expect(report.mismatched.first?.comparison.mismatches.map(\.kind) == [.requests])
    }

    @Test("a session judged on its requests while open is read again, and judged on tokens once it saves")
    func openThenSaved() throws {
        let fixture = try makeFixture()
        defer { try? FileManager.default.removeItem(at: fixture.home) }
        let holder = TestDefaults(prefix: "dataCanary")
        defer { holder.cleanup() }
        let ledger = DataCanaryLedger(defaults: holder.defaults)

        // Idle with no counters yet: its requests are judged, its tokens wait.
        let first = DataCanary.runAndPublish(container: fixture.container, sources: fixture.sources,
                                             ledger: ledger, now: now)
        let open = try #require(first.checked.first { $0.sessionId == Self.bare })
        #expect(open.tokenSkip == .noCounters)
        #expect(!open.settled)
        #expect(Set(open.comparison.ratios.keys) == [.requests])
        // Recorded for good: token check run, or one that never can.
        #expect(ledger.judged(now: now) == [Self.fresh, Self.longLived, Self.short])
        #expect(ledger.pending(now: now) == [Self.bare, Self.goneOn])
        #expect(DataCanary.newlyChecked(first, counted: []) == 5)
        #expect(DataCanary.logLine(open).contains("(tokens no_counters, read again next run)"))
        #expect(DataCanary.summaryLine(first).contains("awaiting counters 2"))

        // It exits cleanly a day later: its counters land in its transcript,
        // and Pacer reads to the new end.
        let url = fixture.sources.roots[0].projectsDirectory
            .appendingPathComponent("-Users-someone-Code-acme/\(Self.bare).jsonl")
        let handle = try FileHandle(forWritingTo: url)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data((costStateLine(session: Self.bare, output: 100_000) + "\n").utf8))
        try handle.close()
        let later = now.addingTimeInterval(86_400)
        try FileManager.default.setAttributes([.modificationDate: later.addingTimeInterval(-3600)],
                                              ofItemAtPath: url.path)
        let size = try #require(try url.resourceValues(forKeys: [.fileSizeKey]).fileSize)
        let context = ModelContext(fixture.container)
        let path = url.standardizedFileURL.path
        let cursor = try #require(try context.fetch(FetchDescriptor<JSONLFileCursor>(
            predicate: #Predicate { $0.path == path })).first)
        cursor.byteOffset = Int64(size)
        try context.save()

        let counted = ledger.pending(now: later)
        let second = DataCanary.runAndPublish(container: fixture.container, sources: fixture.sources,
                                              ledger: ledger, now: later)
        let closed = try #require(second.checked.first { $0.sessionId == Self.bare })
        #expect(closed.tokenSkip == nil)
        #expect(closed.counters == .transcript)
        #expect(closed.comparison.ratios[.output] != nil)
        #expect(closed.comparison.matched)
        #expect(ledger.judged(now: later).contains(Self.bare))
        #expect(ledger.pending(now: later) == [Self.goneOn])
        // Each session counted once: both were counted on the first run.
        #expect(Set(second.checked.map(\.sessionId)) == [Self.bare, Self.goneOn])
        #expect(DataCanary.newlyChecked(second, counted: counted) == 0)
    }

    @Test("waiting for counters is not waiting once the requests mismatch, nor for a reason that holds")
    func settled() {
        func session(_ skip: Canary.SkipReason?, _ mismatches: [Canary.Mismatch] = []) -> DataCanary.CheckedSession {
            DataCanary.CheckedSession(
                sessionId: Self.bare, ccVersion: nil,
                comparison: Canary.Comparison(ratios: [.requests: 1], mismatches: mismatches),
                tokenSkip: skip)
        }
        for skip in [Canary.SkipReason.noCounters, .turnsAfterSave, .notFinished] {
            #expect(!session(skip).settled, "\(skip)")
            #expect(session(skip, [.init(kind: .requests, ratio: 2)]).settled, "\(skip)")
        }
        for skip in [nil, Canary.SkipReason.derived, .countersShort, .tooOld, .noTiming,
                     .beganBeforeProcess, .ranOtherWorkFirst] {
            #expect(session(skip).settled, "\(String(describing: skip))")
        }
    }
}
