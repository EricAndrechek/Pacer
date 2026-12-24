import Foundation
@testable import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

/// A minute of a busy engine as the app hears it, and how many questions the app asks in it.
///
/// 11 `usage` and 9 `limits` events, a minute of a busy Mac once #836 is in (measured 2026-12-24),
/// to the reads that are there with the dashboard open and the menu closed, each with its call's
/// topics and pace. The recorded answers reply, the limits a little newer at each `limits` event,
/// as new readings make them. The minute is played `speed` times faster, every pace shortened
/// alike. It prints what it counted: what `AnswerMemo` and `.reads`' pace save.
@Suite @MainActor struct AMinuteOfChangesTests {
    private static let speed = 6.0
    /// What the recorded answers are of.
    private static let now = Say.at("15 20:00")

    @Test func eachQuestionIsAskedOnceForEachChange() async throws {
        async let before = minute(keepsAnswers: false, usual: .seconds(1))
        async let kept = minute(keepsAnswers: true, usual: .seconds(1))
        async let slower = minute(keepsAnswers: false, usual: .seconds(5))
        async let both = minute(keepsAnswers: true, usual: .seconds(5))
        let counts = try await [("asked each time, 1 s", before), ("kept, 1 s", kept),
                                ("asked each time, 5 s", slower), ("kept, 5 s", both)]
        for (name, count) in counts {
            let routes = count.byRoute.sorted { ($1.value, $0.key) < ($0.value, $1.key) }
                .map { "\($0.key) \($0.value)" }.joined(separator: ", ")
            let seats = count.bySeat.sorted { $0.key < $1.key }.map { "\($0.key) \($0.value)" }.joined(separator: ", ")
            print("[AMinuteOfChanges] \(name): \(count.total) a minute (\(count.events) events) · \(routes) · asked by \(seats)")
        }
        // With answers kept 3 s (they were 30 s once: the daemon keeps limits 1 s, and what moves with
        // the clock needs no event), the replay gives 81 asked against 57 kept at the usual pace and
        // 81 against 58 at 5 s: about 24 a minute fewer, near a third. (113 against 71 and 113
        // against 67 before the toolbar's pill, the limits' source and what was spent over the plan
        // asked every 30 s, and today's sum asked what today's cards ask; 149 against 99 and 150 against
        // 94 before today's sum, its cards, the Now tile and the label's today all asked every 15 s
        // and the day's budget only when a setting changed; 181 against 128 and 166 against 116
        // before the Now tile asked every 10 s, the last days every 30 s, and the pace card kept
        // the readings of its lines: 12-24.) The saving is the burst of
        // readers right after one event, which 3 s still covers. Held to a tenth: how
        // many share an answer moves with how busy the Mac is, and `AnswerMemoTests` holds the rule
        // itself. What the pace saves here is a few, and it moves with the moments the events come
        // at, so it is not held to anything.
        for (asked, kept) in [(counts[0].1, counts[1].1), (counts[2].1, counts[3].1)] {
            #expect(kept.total * 10 < asked.total * 9, "\(kept.total) of \(asked.total)")
        }
    }

    struct Count {
        let total: Int
        let byRoute: [String: Int]
        let events: Int
        /// How often each view asked.
        let bySeat: [String: Int]
    }

    /// One view's `.reads`.
    private struct Seat {
        let name: String
        let topics: Set<Topic>
        /// Nil for `.reads`' usual one.
        let pace: Duration?
        let read: @Sendable (PacerClient) async throws -> Void

        init(_ name: String, _ topics: Set<Topic>, _ pace: Duration?,
             _ read: @escaping @Sendable (PacerClient) async throws -> Void) {
            (self.name, self.topics, self.pace, self.read) = (name, topics, pace, read)
        }
    }

    /// As the app has them, `App/` at the time of writing.
    private static func seats() -> [Seat] {
        let now = Self.now
        let lines = PaceLines()
        let pinned = "bbbbbbbb-2222-4222-8222-0000000000b2"
        return [
            // The window: its title, the models' colours, the toolbar, the account picker.
            Seat("title", [.limits, .accounts], nil) { _ = try await ShownLimits($0, .init(account: nil, pinned: [])) },
            Seat("palette", [.usage], .seconds(600)) { _ = try await $0.usage(UsageQuestion(by: [.model])) },
            Seat("freshness", [.usage, .limits], .seconds(30)) { _ = try await LastHeard($0, account: nil) },
            Seat("scope", [.accounts], .seconds(60)) { _ = try await ScopeChoice.read($0) },
            // The dashboard.
            Seat("remarks", [.usage], .seconds(60)) { _ = try await DashboardRemarks($0, account: nil, now: now) },
            Seat("limit source", [.limits, .accounts], .seconds(30)) { _ = try await LimitSource.read($0, account: nil) },
            Seat("welcome", [.usage, .limits], .seconds(3600)) { _ = try await LastHeard($0, account: nil) },
            Seat("now", [.usage], .seconds(15)) { _ = try await HappeningNow($0, .init(account: nil, minute: now)) },
            Seat("today", [.usage], .seconds(15)) { _ = try await TodaysUse($0, .init(account: nil), now: now) },
            Seat("budget", [.settings], .seconds(2)) { _ = try await DayBudget($0) },
            Seat("today's pace", [.usage], .seconds(30)) { _ = try await TodaysPace($0, account: nil, now: now) },
            Seat("overage", [.limits, .accounts], .seconds(30)) { _ = try await Overage($0, account: nil) },
            Seat("pace", [.limits, .accounts], .seconds(5)) {
                _ = try await PaceCard($0, scope: nil, lines: lines, now: now)
            },
            Seat("past cycles", [.limits, .accounts], .seconds(300)) { _ = try await PastCycles($0, account: nil) },
            Seat("accounts used", [.usage, .accounts], .seconds(60)) { _ = try await AccountsUsed($0) },
            Seat("today's parts", [.usage], .seconds(15)) { _ = try await TodaysParts($0, account: nil, now: now) },
            Seat("last days", [.usage], .seconds(30)) { _ = try await LastDays($0, account: nil, now: now) },
            // The menu bar, a chip pinned, and what drops down from it while it is closed.
            Seat("label", [.limits, .accounts], nil) {
                _ = try await ShownLimits($0, .init(account: nil, pinned: [pinned]))
            },
            Seat("label's today", [.usage], .seconds(15)) { _ = try await TodaysUse($0, .init(account: nil), now: now) },
            Seat("menu", [.limits, .accounts], .seconds(60)) {
                _ = try await MenuBlock.read($0, .init(scope: nil, opening: 0), now: now)
            },
        ]
    }

    /// When in the minute each comes. What was used on the engine's beat, as it takes in every 5 s,
    /// with one beat that had nothing. A reading whenever one of the sessions tells of one: anywhere,
    /// a fixed draw with as many close together as is usual (4 of 8 gaps under 5 s).
    private static let events: [(at: Double, topic: String)] = {
        let usage = (0..<12).filter { $0 != 7 }.map { (at: Double($0) * 5 + 0.5, topic: "usage") }
        var seed: UInt64 = 2
        let limits = (0..<9).map { _ in
            seed = seed &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            return (at: Double(seed >> 11) / Double(UInt64(1) << 53) * 60, topic: "limits")
        }
        return (usage + limits).sorted { $0.at < $1.at }
    }()

    @MainActor
    private final class Heard {
        var events = 0
    }

    @MainActor
    private final class Tally {
        var answered: [Int]
        var failed: [String] = []
        init(_ count: Int) { answered = Array(repeating: 0, count: count) }
    }

    private func minute(keepsAnswers: Bool, usual: Duration) async throws -> Count {
        let answers = try Answers()
        let rig = Rig(keepsAnswers: keepsAnswers) { answers.answer($0) }
        await rig.start()
        let seats = Self.seats()
        let tally = Tally(seats.count)
        let readings = seats.enumerated().map { index, seat in
            let least = (seat.pace ?? usual) / Self.speed
            let reading = Reading<Int, Bool>(
                feed: rig.feed, topics: seat.topics, question: index,
                read: { daemon, _ in try await seat.read(daemon); return true },
                pace: .init(least: least, most: least, afterTrouble: .seconds(5) / Self.speed))
            return Task { @MainActor in
                await reading.run { result in
                    switch result {
                    case .success: tally.answered[index] += 1
                    case .failure(let trouble): tally.failed.append("\(seat.name): \(trouble)")
                    }
                }
            }
        }
        defer {
            readings.forEach { $0.cancel() }
            rig.feed.stop()
            rig.daemon.stop()
        }
        // As the page is built: everybody asks once.
        #expect(await until { tally.answered.allSatisfy { $0 > 0 } || !tally.failed.isEmpty })
        #expect(tally.failed.isEmpty, "\(tally.failed)")
        try await Task.sleep(for: .seconds(1) / Self.speed)
        let mark = rig.daemon.questions.count
        let answeredBefore = tally.answered
        // What a reader that asks once each event was heard sees: the new bytes. A memo that never
        // emptied, or not before it told of the event, hands out the old ones, and the count above
        // would look the better for it. Its own stream, so as to know when the client heard.
        let client = rig.feed.client
        let heard = Heard()
        let listening = Task { @MainActor in
            for await change in client.changes(pause: { _ in .seconds(600) }) {
                if case .changed = change { heard.events += 1 }
            }
        }
        defer { listening.cancel() }
        var seen: AllLimits = try await client.answer("/v1/limits", [("probe", "1")])
        let start = ContinuousClock.now
        for (number, event) in Self.events.enumerated() {
            try await Task.sleep(until: start + .seconds(event.at / Self.speed), clock: .continuous)
            if event.topic == "limits" { answers.readAgain() }
            rig.changes.say(event.topic)
            #expect(await until { heard.events > number }, "event \(number) not heard")
            guard event.topic == "limits" else { continue }
            let now: AllLimits = try await client.answer("/v1/limits", [("probe", "1")])
            #expect(now != seen, "a read after limits event \(number) was the old answer")
            seen = now
        }
        try await Task.sleep(until: start + .seconds(60 / Self.speed), clock: .continuous)
        #expect(tally.failed.isEmpty, "\(tally.failed)")
        let asked = rig.daemon.questions[mark...].filter {
            // Not the test's own reads, which check what the readers are handed.
            !$0.hasPrefix("/v1/changes") && $0 != "/" && !$0.hasPrefix("/v1/limits?probe")
        }
        let routes = Dictionary(asked.map { (String($0.prefix { $0 != "?" }), 1) }, uniquingKeysWith: +)
        let bySeat = Dictionary(uniqueKeysWithValues: seats.indices.map {
            (seats[$0].name, tally.answered[$0] - answeredBefore[$0])
        })
        return Count(total: asked.count, byRoute: routes, events: Self.events.count, bySeat: bySeat)
    }

    /// The recorded answers, by route.
    private final class Answers: Sendable {
        private static let core = URL(filePath: #filePath).appending(path: "../../../../core").standardizedFileURL
        private let files: [String: String]
        private let read = Mutex(0)

        init() throws {
            func file(_ name: String) throws -> String {
                try String(contentsOf: Self.core.appending(path: name), encoding: .utf8)
            }
            files = [
                "/v1/snapshot": try file("testdata/api/snapshot.json"),
                "/v1/snapshot?account": try file("testdata/api/snapshot-of-an-account.json"),
                "/v1/accounts": try file("testdata/api/accounts.json"),
                "/v1/sessions": try file("testdata/api/sessions.json"),
                "/v1/session": try file("testdata/api/session.json"),
                "/v1/limits": try file("crates/pacer/tests/screens/limits.json"),
                "/v1/limits/forecast": #"{"forecasts":[]}"#,
                "/v1/limits/forecast/compare": try file("testdata/api/limits-forecast-compare.json"),
                "/v1/limits/readings": try file("crates/pacer/tests/screens/readings.json"),
                "/v1/limits/cycles": try file("crates/pacer/tests/screens/limit-cycles.json"),
                "/v1/usage": try file("crates/pacer/tests/screens/usage-of-days-by-model.json"),
                "/v1/usage/compared": try file("crates/pacer/tests/screens/compared.json"),
                "/v1/settings": try file("crates/pacer/tests/screens/settings.json"),
                "/v1/settings/": try file("crates/pacer/tests/screens/setting-nobody-said.json"),
            ]
        }

        /// A new reading of the limits, as a `limits` event tells of.
        func readAgain() { read.withLock { $0 += 1 } }

        func answer(_ request: FakeDaemon.Request) {
            let path = String(request.path.prefix { $0 != "?" })
            let key = path.hasPrefix("/v1/settings/") ? "/v1/settings/"
                : path == "/v1/snapshot" && request.path.contains("account=") ? "/v1/snapshot?account" : path
            guard var body = files[key] else { return request.answer("404 Not Found", body: "No such route.") }
            if key == "/v1/limits" {
                let second = read.withLock { $0 } % 60
                body = body.replacingOccurrences(of: "19:55:00Z", with: "19:55:\(second < 10 ? "0" : "")\(second)Z")
            }
            request.answer(body: body)
        }
    }
}
