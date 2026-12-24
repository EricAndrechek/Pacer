import Foundation
@testable import PacerClient
import PacerTestSandbox
import Synchronization
import Testing

/// One answer for each question while nothing changed (`AnswerMemo`), counted at a socket that
/// answers with the recorded answers of the Rust tests.
///
/// Each client's memo goes by a clock that stands still unless a test moves it, so that a loaded Mac
/// cannot make an answer grow old (3 s) between two reads of one test.
@Suite struct AnswerMemoTests {
    @Test func sixReadersOfOneQuestionAfterAChangeAskItOnce() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        await daemon.says("limits", to: ear)

        // As six views ask, on one event, at the same moment.
        daemon.hold("/v1/accounts")
        let readers = (0..<6).map { _ in Task { try await client.accounts() } }
        #expect(await until { client.memo?.waiting(at: "/v1/accounts") == 6 })
        daemon.letGo()
        var answers: [Accounts] = []
        for reader in readers { answers.append(try await reader.value) }
        #expect(Set(answers.map(\.activeAccountId)).count == 1 && answers.allSatisfy { $0 == answers[0] })
        #expect(answers[0].accounts.count > 1)
        // And as they ask a moment later.
        for _ in 0..<6 { #expect(try await client.accounts() == answers[0]) }
        #expect(daemon.asked("/v1/accounts") == 1)
    }

    /// A shortcut's "Catch up" then "Get usage": the daemon answers `/?fresh` before its stream wakes.
    @Test func catchingUpEmptiesWhatWasKept() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 1)
        _ = try await client.catchUp()
        #expect(client.memo?.count == 0)
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    /// What `make render-live HOLD=…` prints as the engine's load.
    @Test func theLoadCountsAQuestionOnceAndEachReadersBytes() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let load = PacerClientLoad()
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks), load: load)
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        let once = load.now
        #expect(once.questions == 1 && once.received > 0 && once.decoded == once.received)
        _ = try await client.accounts()
        // The kept answer was decoded again, and nobody was asked for it.
        #expect(load.now == .init(questions: 1, received: once.received, decoded: 2 * once.received, changes: 0))
        #expect(load.byRoute == ["/v1/accounts": .init(questions: 1, received: once.received)])
        await daemon.says("limits", to: ear)
        #expect(load.now.changes == 1)
        // Nothing of whose it is: an account's id is an organization's.
        #expect(PacerClientLoad.kind(of: "/v1/usage?from=2026-12-24&grain=day&by=model,session&account=a1&session=s1&session=s2")
            == "/v1/usage?from&grain=day&by=model,session&account&session")
    }

    @Test func aChangeHasItAskedAgain() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        _ = try await client.accounts()
        // Of any topic, also one that this app does not know.
        await daemon.says("projects", to: ear)
        _ = try await client.accounts()
        // Which nobody hears of, as it is for a newer app's answers.
        #expect(client.memo?.count == 1)
        daemon.say("a-topic-of-a-newer-pacer")
        #expect(await until { client.memo?.count == 0 })
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 3)
    }

    /// The app's own setting is in the next answer, also where the daemon said no.
    @Test func whatThisClientChangesIsAskedForAgain() async throws {
        let daemon = try Daemon { request in
            guard request.method == "PUT", request.body == "false" else { return false }
            request.answer("400 Bad Request", body: "No.")
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.setting(.alertsOn)
        _ = try await client.setting(.alertsOn)
        try await client.set(.alertsOn, to: .bool(true))
        _ = try await client.setting(.alertsOn)
        try await client.remove(.alertsOn)
        _ = try await client.setting(.alertsOn)
        await #expect(throws: PacerClientError.refused("No.")) { try await client.set(.alertsOn, to: .bool(false)) }
        _ = try await client.setting(.alertsOn)
        _ = try await client.setting(.alertsOn)
        #expect(daemon.asked("/v1/settings/alerts.on") == 4 + 3)
        #expect(daemon.fake.changes.count == 3)
    }

    @Test func nothingIsKeptOnceTheStreamEnds() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 1)
        // As when the daemon is replaced: nobody would tell of a change any more.
        daemon.hangUp()
        #expect(await until { ear.heard.contains { if case .away = $0 { true } else { false } } })
        _ = try await client.accounts()
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 3)
        #expect(client.memo?.count == 0)
    }

    /// A client that nobody listens with, as a shortcut's, asks each time, as it always did.
    @Test func withoutAStreamEachQuestionIsAsked() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        for _ in 0..<3 { _ = try await client.accounts() }
        #expect(daemon.asked("/v1/accounts") == 3)
    }

    /// Of these the daemon tells nobody when they change.
    @Test func whatChangesWithoutAnEventIsAskedEachTime() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        for _ in 0..<2 {
            _ = try await client.about()
            _ = try await client.catchUp()
            _ = try await client.store()
            _ = try await client.apiToken()
        }
        for path in ["/", "/?fresh", "/v1/store", "/v1/api-token"] { #expect(daemon.asked(path) == 2, "\(path)") }
    }

    /// Whoever asks once a change was told is answered anew, and what was on its way then is
    /// answered, but not kept.
    @Test func anAnswerOnItsWayWhileSomethingChangesIsNotKept() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        daemon.hold("/v1/accounts")
        let before = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 1 })
        await daemon.says("usage", to: ear)
        let after = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 2 })
        daemon.letGo()
        _ = try await before.value
        _ = try await after.value
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    @Test func aReaderThatGoesLeavesTheOthersTheirAnswer() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        daemon.hold("/v1/accounts")
        let goes = Task { try await client.accounts() }
        let stays = Task { try await client.accounts() }
        #expect(await until { client.memo?.waiting(at: "/v1/accounts") == 2 })
        goes.cancel()
        // At once, and not when the answer comes.
        await #expect(throws: CancellationError.self) { try await goes.value }
        daemon.letGo()
        _ = try await stays.value
        #expect(daemon.asked("/v1/accounts") == 1)
    }

    @Test func aQuestionNobodyWaitsForAnyMoreIsEnded() async throws {
        let first = Mutex(true)
        let daemon = try Daemon { request in
            guard request.path == "/v1/accounts", first.withLock({ was in defer { was = false }; return was })
            else { return false }
            request.waitForTheEnd()
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        let goes = Task { try await client.accounts() }
        #expect(await until { client.memo?.waiting(at: "/v1/accounts") == 1 && daemon.asked("/v1/accounts") == 1 })
        goes.cancel()
        await #expect(throws: CancellationError.self) { try await goes.value }
        // Ended by the cancellation, well before the client's patience (30 s) would end it.
        #expect(await until(within: 5) { daemon.fake.ended.count.withLock { $0 } == 1 })
        // Asked anew, and not handed what was cancelled.
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    @Test func anAnswerGrowsOldInThreeSeconds() async throws {
        let clock = HandClock()
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: clock.clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        clock.pass(.seconds(2))
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 1)
        clock.pass(.seconds(2))
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    /// `.reads` asks again when a day ends, and nothing tells of that. Handed the answer of a
    /// moment before midnight, "today" would be yesterday until the next change.
    @Test func anAnswerIsNotKeptIntoTheNextDay() async throws {
        let midnight = try #require(Calendar.current.date(
            byAdding: .day, value: 1, to: Calendar.current.startOfDay(for: Date())))
        let clock = HandClock(wall: midnight.addingTimeInterval(-2))
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: clock.clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.accounts()
        clock.pass(.seconds(1))
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 1)
        // Not yet old (3 s), but of another day.
        clock.pass(.seconds(2))
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    /// Asked for before midnight, it can be of yesterday however late it came.
    @Test func anAnswerAskedForYesterdayIsNotKeptToday() async throws {
        let midnight = try #require(Calendar.current.date(
            byAdding: .day, value: 1, to: Calendar.current.startOfDay(for: Date())))
        let clock = HandClock(wall: midnight.addingTimeInterval(-1))
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: clock.clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        daemon.hold("/v1/accounts")
        let late = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 1 })
        clock.pass(.seconds(2))
        daemon.letGo()
        _ = try await late.value
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    /// Who asks after midnight is not handed the question that was asked before it, nor joins it.
    @Test func aReaderAfterMidnightDoesNotJoinAQuestionOfBefore() async throws {
        let midnight = try #require(Calendar.current.date(
            byAdding: .day, value: 1, to: Calendar.current.startOfDay(for: Date())))
        let clock = HandClock(wall: midnight.addingTimeInterval(-1))
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: clock.clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        daemon.hold("/v1/accounts")
        let before = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 1 })
        clock.pass(.seconds(2))
        let after = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 2 })
        daemon.letGo()
        _ = try await before.value
        _ = try await after.value
    }

    /// What was asked before a change, and lands after it, is not kept: the next read is the new one.
    @Test func anAnswerThatLandsAfterAChangeIsNotKept() async throws {
        let epoch = Mutex(0)
        let accounts = try String(contentsOf: URL(filePath: #filePath)
            .appending(path: "../../../../core/testdata/api/accounts.json").standardizedFileURL, encoding: .utf8)
        let daemon = try Daemon { request in
            guard request.path == "/v1/accounts" else { return false }
            // The body is of when it is answered: the old one is let go after the change.
            request.answer(body: accounts.replacingOccurrences(
                of: "aaaaaaaa-1111-4111-8111-0000000000a1",
                with: "aaaaaaaa-1111-4111-8111-00000000000\(epoch.withLock { $0 })"))
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        epoch.withLock { $0 = 1 }
        daemon.hold("/v1/accounts")
        let old = Task { try await client.accounts() }
        #expect(await until { daemon.asked("/v1/accounts") == 1 })
        await daemon.says("accounts", to: ear)
        daemon.letGo()
        let landed = try await old.value
        #expect(landed.activeAccountId?.hasSuffix("1") == true)
        epoch.withLock { $0 = 2 }
        let next = try await client.accounts()
        #expect(next.activeAccountId?.hasSuffix("2") == true)
    }

    /// The change stream empties the memo before it tells anybody, so that a reader who is told and
    /// asks at once is answered anew. Its emptying takes its time here: told first, the reader would
    /// be handed what was kept.
    @Test func theMemoIsEmptiedBeforeAnybodyIsTold() async throws {
        let epoch = Mutex(0)
        let slow = Mutex(false)
        let accounts = try String(contentsOf: URL(filePath: #filePath)
            .appending(path: "../../../../core/testdata/api/accounts.json").standardizedFileURL, encoding: .utf8)
        let daemon = try Daemon { request in
            guard request.path == "/v1/accounts" else { return false }
            request.answer(body: accounts.replacingOccurrences(
                of: "aaaaaaaa-1111-4111-8111-0000000000a1",
                with: "aaaaaaaa-1111-4111-8111-00000000000\(epoch.withLock { $0 })"))
            return true
        }
        defer { daemon.stop() }
        var clocks = HandClock().clocks
        clocks.emptying = { if slow.withLock({ $0 }) { Thread.sleep(forTimeInterval: 0.4) } }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        epoch.withLock { $0 = 1 }
        _ = try await client.accounts()
        epoch.withLock { $0 = 2 }
        slow.withLock { $0 = true }
        daemon.say("accounts")
        #expect(await until { ear.events == 1 })
        let read = try await client.accounts()
        #expect(read.activeAccountId?.hasSuffix("2") == true)
    }

    /// One that came without a length and broke off would be handed to everybody.
    @Test func onlyAnAnswerReadWholeIsKept() async throws {
        let first = Mutex(true)
        let daemon = try Daemon { request in
            guard first.withLock({ was in defer { was = false }; return was }) else { return false }
            request.send("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"generatedAt\":\"2026-10-")
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        await #expect(throws: PacerClientError.brokenOff) { try await client.accounts() }
        _ = try await client.accounts()
        _ = try await client.accounts()
        #expect(daemon.asked("/v1/accounts") == 2)
    }

    @Test func aRefusalIsNotKept() async throws {
        let first = Mutex(true)
        let daemon = try Daemon { request in
            guard first.withLock({ was in defer { was = false }; return was }) else { return false }
            request.answer("400 Bad Request", body: "Unknown account zz.")
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        await #expect(throws: PacerClientError.unknownAccount) { try await client.snapshot(account: "zz") }
        _ = try await client.snapshot(account: "zz")
        _ = try await client.snapshot(account: "zz")
        #expect(daemon.asked("/v1/snapshot?account=zz") == 2)
    }

    /// A week of readings is 0.5 to 1 MB: shared while it is on its way, and asked for again after.
    @Test func aLargeAnswerIsSharedAndNotKept() async throws {
        let large = #"{"generatedAt":"2026-10-15T20:00:00Z","sessions":[],"more":""#
            + String(repeating: "x", count: 300_000) + #""}"#
        let daemon = try Daemon { request in
            guard request.path.hasPrefix("/v1/sessions") else { return false }
            request.answer(body: large)
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        _ = try await client.sessions()
        _ = try await client.sessions()
        #expect(daemon.asked("/v1/sessions") == 2)
        daemon.hold("/v1/sessions")
        let readers = (0..<3).map { _ in Task { try await client.sessions() } }
        #expect(await until { client.memo?.waiting(at: "/v1/sessions") == 3 })
        daemon.letGo()
        for reader in readers { _ = try await reader.value }
        #expect(daemon.asked("/v1/sessions") == 3)
        #expect(client.memo?.count == 0)
    }

    @Test func atMostThirtyTwoAnswersAreKeptAndTheLeastUsedGoes() async throws {
        let daemon = try Daemon()
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        for within in 1...33 { _ = try await client.sessions(within: within) }
        #expect(client.memo?.count == 32)
        _ = try await client.sessions(within: 2)
        _ = try await client.sessions(within: 1)
        #expect(daemon.asked("/v1/sessions?within=2") == 1)
        #expect(daemon.asked("/v1/sessions?within=1") == 2)
        #expect(client.memo?.count == 32)
    }

    @Test func atMostTwoMegabytesAreKept() async throws {
        let answer = #"{"generatedAt":"2026-10-15T20:00:00Z","sessions":[],"more":""#
            + String(repeating: "x", count: 250_000) + #""}"#
        let daemon = try Daemon { request in
            guard request.path.hasPrefix("/v1/sessions") else { return false }
            request.answer(body: answer)
            return true
        }
        defer { daemon.stop() }
        let client = PacerClient(socket: daemon.socket, memo: AnswerMemo(clocks: HandClock().clocks))
        let ear = await Ear(client)
        defer { ear.stop() }
        for within in 1...9 { _ = try await client.sessions(within: within) }
        #expect(client.memo?.count == 8)
        #expect(try #require(client.memo?.bytes) <= 2 << 20)
        _ = try await client.sessions(within: 9)
        _ = try await client.sessions(within: 1)
        #expect(daemon.asked("/v1/sessions?within=9") == 1)
        #expect(daemon.asked("/v1/sessions?within=1") == 2)
    }
}

// MARK: - The daemon, and who listens to it

/// A daemon with the recorded answers, a stream of changes that the test speaks on, and answers
/// that it can hold back.
private final class Daemon: Sendable {
    private static let core = URL(filePath: #filePath).appending(path: "../../../../core").standardizedFileURL

    private final class Room: Sendable {
        let streams = Mutex<[FakeDaemon.Request]>([])
        let held = Mutex<Set<String>>([])
        let revision = Mutex(0)
    }

    let fake: FakeDaemon
    private let room: Room
    var socket: String { fake.socket }

    /// `answer` has the first word: true when it answered.
    init(_ answer: @escaping @Sendable (FakeDaemon.Request) -> Bool = { _ in false }) throws {
        let accounts = try Self.recorded("testdata/api/accounts.json")
        let sessions = try Self.recorded("testdata/api/sessions.json")
        let snapshot = try Self.recorded("testdata/api/snapshot-of-an-account.json")
        let setting = try Self.recorded("crates/pacer/tests/screens/setting.json")
        let room = Room()
        self.room = room
        fake = FakeDaemon { request in
            if request.path.hasPrefix("/v1/changes") {
                request.send("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                room.streams.withLock { $0.append(request) }
                request.waitForTheEnd()
                return
            }
            while room.held.withLock({ $0.contains(String(request.path.prefix { $0 != "?" })) }) {
                usleep(2000)
            }
            if answer(request) { return }
            let path = request.path.prefix { $0 != "?" }
            switch path {
            case "/v1/accounts": request.answer(body: accounts)
            case "/v1/sessions": request.answer(body: sessions)
            case "/v1/snapshot": request.answer(body: snapshot)
            case "/": request.answer(body: #"{"name":"Pacer","version":"1.2.3","schemaVersion":1}"#)
            case "/v1/store": request.answer(body: #"{"bytes":1,"isRead":true}"#)
            case "/v1/api-token": request.answer(body: #"{"isSet":false}"#)
            case let path where path.hasPrefix("/v1/settings/"): request.answer(body: setting)
            default: request.answer("404 Not Found", body: "No such route.")
            }
        }
    }

    private static func recorded(_ name: String) throws -> String {
        try String(contentsOf: core.appending(path: name), encoding: .utf8)
    }

    /// How often `address` was asked, its parameters and all.
    func asked(_ address: String) -> Int { fake.questions.filter { $0 == address }.count }

    /// Answers to a path wait until `letGo`, whatever their parameters.
    func hold(_ path: String) { room.held.withLock { _ = $0.insert(path) } }
    func letGo() { room.held.withLock { $0 = [] } }

    func say(_ topic: String) {
        let revision = room.revision.withLock { $0 += 1; return $0 }
        for stream in room.streams.withLock({ $0 }) {
            stream.send("event: changes\ndata: {\"revision\":\(revision),\"topics\":[\"\(topic)\"]}\n\n")
        }
    }

    /// And waits until the client heard it, which is after what it kept was let go.
    func says(_ topic: String, to ear: Ear) async {
        let before = ear.events
        say(topic)
        _ = await until { ear.events == before + 1 }
    }

    func hangUp() { room.streams.withLock { $0 }.forEach { $0.hangUp() } }

    func stop() {
        hangUp()
        fake.stop()
    }
}

/// What a client's change stream says, as the app's `CoreFeed` listens to it.
private final class Ear: Sendable {
    private let said = Mutex<[Change]>([])
    private let listening = Mutex<Task<Void, Never>?>(nil)

    /// Once it listens. It does not try again within a test.
    init(_ client: PacerClient) async {
        let task = Task { [self] in
            for await change in client.changes(pause: { _ in .seconds(600) }) { said.withLock { $0.append(change) } }
        }
        listening.withLock { $0 = task }
        _ = await until { self.heard.contains(.connected) }
    }

    var heard: [Change] { said.withLock { $0 } }
    var events: Int { heard.filter { if case .changed = $0 { true } else { false } }.count }

    func stop() { listening.withLock { $0 }?.cancel() }
}

/// The memo's clocks, moved by the test.
private final class HandClock: Sendable {
    private let start = ContinuousClock.now
    private let wallStart: Date
    private let passed = Mutex(Duration.zero)

    init(wall: Date = Date()) { wallStart = wall }

    func pass(_ time: Duration) { passed.withLock { $0 += time } }

    var clocks: AnswerMemo.Clocks {
        AnswerMemo.Clocks(
            uptime: { [self] in start + passed.withLock { $0 } },
            wall: { [self] in wallStart.addingTimeInterval(Double(passed.withLock { $0 }.components.seconds)) })
    }
}

/// Waits until `true`, and gives up after a time that a loaded Mac still keeps.
private func until(within seconds: Int = 30, _ what: () -> Bool) async -> Bool {
    for _ in 0..<(seconds * 50) {
        if what() { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return what()
}
