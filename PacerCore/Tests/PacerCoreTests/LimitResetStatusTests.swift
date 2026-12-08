import Foundation
import Testing
@testable import PacerCore

/// An account's limit resets as parsed and kept (#594).
@Suite struct LimitResetStatusTests {

    private static let readAt = Date(timeIntervalSince1970: 1_900_000_000)

    private static func block(_ json: String) throws -> Any {
        try JSONSerialization.jsonObject(with: Data(json.utf8))
    }

    private static func iso(_ text: String) throws -> Date {
        try #require(parseOAuthISO8601(text))
    }

    private static func grant(_ kind: LimitResetStatus.Kind, left: Int, total: Int = 1,
                              endsAt: Date? = nil, usableNow: Bool = false,
                              paused: Bool = false) -> LimitResetStatus.Grant {
        LimitResetStatus.Grant(kind: kind, left: left, total: total, endsAt: endsAt,
                               usableNow: usableNow, paused: paused)
    }

    private static func status(_ grants: [LimitResetStatus.Grant], eligible: Bool = true,
                               readAt: Date = readAt) -> LimitResetStatus {
        LimitResetStatus(grants: grants, cooldownUntil: nil, eligible: eligible,
                         ineligibleReason: nil, readAt: readAt)
    }

    // MARK: - Parsing

    /// The fixture is inferred from Claude Code 2.1.337's field list
    /// (`LimitResetsProbeTests.inferredBody`), not captured from the server.
    @Test("the inferred answer parses to its grants, kinds, counts and dates")
    func parsesTheInferredAnswer() throws {
        let answer = LimitResetsProbe.Answer(
            status: 200, body: Data(LimitResetsProbeTests.inferredBody.utf8), organizationId: "orgA")
        guard case .status(let status) = LimitResetStatus.update(
            from: answer, account: "orgA", at: Self.readAt)
        else {
            Issue.record("no status from the inferred answer")
            return
        }
        let cooldown = try Self.iso("2031-02-03T09:00:00Z")
        let weeklyEnd = try Self.iso("2031-03-01T00:00:00Z")
        let fableEnd = try Self.iso("2031-03-08T00:00:00Z")
        #expect(status.eligible)
        #expect(status.ineligibleReason == nil)
        #expect(status.readAt == Self.readAt)
        #expect(status.cooldownUntil == cooldown)
        #expect(status.grants == [
            Self.grant(.weekly, left: 1, total: 2, endsAt: weeklyEnd, usableNow: true),
            Self.grant(.fable, left: 1, total: 1, endsAt: fableEnd),
        ])
    }

    @Test("a grant's kind follows Claude Code's rule: gives-back, then type, then what it clears")
    func kinds() {
        typealias S = LimitResetStatus
        #expect(S.kind(givesBackWeekly: true, type: .weekly, clears: ["five_hour"]) == .fable)
        #expect(S.kind(givesBackWeekly: false, type: .session, clears: ["seven_day"]) == .session)
        #expect(S.kind(givesBackWeekly: false, type: .full, clears: []) == .full)
        #expect(S.kind(givesBackWeekly: false, type: nil, clears: ["five_hour"]) == .session)
        #expect(S.kind(givesBackWeekly: false, type: nil, clears: ["seven_day", "seven_day_opus"]) == .weekly)
        #expect(S.kind(givesBackWeekly: false, type: nil, clears: ["five_hour", "seven_day"]) == .full)
        #expect(S.kind(givesBackWeekly: false, type: nil, clears: []) == .full)
    }

    @Test("a grant without a whole resets_left is dropped; every other field has a default")
    func grantsParseOrSkip() throws {
        typealias S = LimitResetStatus
        let bare = try Self.block(#"{"resets_left":2}"#)
        #expect(S.parse(grant: bare) == Self.grant(.full, left: 2, total: 0))
        let paused = try Self.block(#"{"resets_left":1.0,"type":"weekly","paused":true}"#)
        #expect(S.parse(grant: paused) == Self.grant(.weekly, left: 1, total: 0, paused: true))
        for bad in [#"{"resets_total":2}"#, #"{"resets_left":1.5}"#, #"{"resets_left":-1}"#,
                    #"{"resets_left":"1"}"#, #"{"resets_left":true}"#, #"{"resets_left":null}"#,
                    #"[1]"#, #""grant""#] {
            let raw = try JSONSerialization.jsonObject(with: Data(bad.utf8), options: .fragmentsAllowed)
            #expect(S.parse(grant: raw) == nil, "\(bad)")
        }
        // A type that is not one of the three, a date that is not one, and
        // numbers where booleans belong: defaults, not a dropped grant.
        let loose = try Self.block(
            #"{"resets_left":1,"type":"fable","ends_at":"soon","usable_now":1,"paused":0,"clears":[3,"five_hour"]}"#)
        #expect(S.parse(grant: loose) == Self.grant(.session, left: 1, total: 0))
    }

    @Test("a block without a boolean eligible is no status; one with it parses whatever else it has")
    func blocksParseOrSkip() throws {
        typealias S = LimitResetStatus
        #expect(S.parse(block: nil, readAt: Self.readAt) == nil)
        #expect(S.parse(block: NSNull(), readAt: Self.readAt) == nil)
        let noEligible = try Self.block(#"{"grants":[]}"#)
        #expect(S.parse(block: noEligible, readAt: Self.readAt) == nil)
        let numberEligible = try Self.block(#"{"eligible":1}"#)
        #expect(S.parse(block: numberEligible, readAt: Self.readAt) == nil)
        let ineligibleBlock = try Self.block(
            #"{"eligible":false,"ineligible_reason":"cli_version","grants":"none"}"#)
        let ineligible = try #require(S.parse(block: ineligibleBlock, readAt: Self.readAt))
        #expect(!ineligible.eligible)
        #expect(ineligible.ineligibleReason == "cli_version")
        #expect(ineligible.grants.isEmpty)
        let mixedBlock = try Self.block(
            #"{"eligible":true,"ineligible_reason":null,"grants":[{"resets_left":1},7,{"label":"x"}]}"#)
        let mixed = try #require(S.parse(block: mixedBlock, readAt: Self.readAt))
        #expect(mixed.grants.count == 1)
        #expect(mixed.ineligibleReason == nil)
    }

    @Test("what a read says about the stored status: keep it, replace it, or clear it")
    func updates() {
        typealias S = LimitResetStatus
        func update(_ status: Int?, _ body: String, org: String? = "orgA") -> S.Update {
            S.update(from: .init(status: status, body: Data(body.utf8), organizationId: org),
                     account: "orgA", at: Self.readAt)
        }
        let withBlock = #"{"cedar_ember":{"eligible":true,"grants":[{"resets_left":1,"type":"weekly"}]}}"#
        #expect(update(200, withBlock) == .status(Self.status([Self.grant(.weekly, left: 1, total: 0)])))
        // No header is no evidence against the lane's account, as in the poll.
        #expect(update(200, withBlock, org: nil) == .status(Self.status([Self.grant(.weekly, left: 1, total: 0)])))
        // The server answered and said nothing about limit resets.
        #expect(update(200, #"{"five_hour":null}"#) == .clear)
        #expect(update(200, #"{"cedar_ember":null}"#) == .clear)
        // Nothing usable: what is stored stands.
        #expect(update(200, withBlock, org: "orgB") == .keep)
        #expect(update(200, "<html>") == .keep)
        #expect(update(403, withBlock) == .keep)
        #expect(update(500, "{}") == .keep)
        #expect(update(nil, "") == .keep)
    }

    // MARK: - What is shown

    @Test("held grants: something left, not paused, not ended, eligible, read within a day")
    func held() {
        let now = Self.readAt.addingTimeInterval(3600)
        let later = now.addingTimeInterval(3600)
        let status = Self.status([
            Self.grant(.weekly, left: 2, endsAt: later.addingTimeInterval(3600)),
            Self.grant(.weekly, left: 1, endsAt: later),
            Self.grant(.fable, left: 1),
            Self.grant(.session, left: 0, usableNow: true),
            Self.grant(.full, left: 1, paused: true),
            Self.grant(.session, left: 3, endsAt: now.addingTimeInterval(-1)),
        ])
        #expect(status.heldCount(at: now) == 4)
        #expect(status.heldByKind(at: now) == [
            .init(kind: .weekly, left: 3, useBy: later),
            .init(kind: .fable, left: 1, useBy: nil),
        ])
        // The weekly grants lapse; the Fable one has no end.
        #expect(status.heldCount(at: Self.readAt.addingTimeInterval(86_400)) == 1)
        // Past a day unread, nothing: the count would be a guess.
        #expect(status.heldCount(at: Self.readAt.addingTimeInterval(86_400 + 1)) == 0)
        #expect(Self.status([Self.grant(.weekly, left: 1)], eligible: false).heldCount(at: now) == 0)
        #expect(Self.status([]).heldByKind(at: now).isEmpty)
    }

    // MARK: - Where it is kept

    @Test("statuses survive a relaunch; ones past a day are dropped")
    func storeRoundTrip() throws {
        let suite = "pacer.test.limitResetStatus.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        #expect(LimitResetStatusStore.load(from: defaults).isEmpty)
        let fresh = Self.status([Self.grant(.weekly, left: 1, endsAt: Self.readAt.addingTimeInterval(500_000))])
        let old = Self.status([Self.grant(.fable, left: 1)], readAt: Self.readAt.addingTimeInterval(-90_000))
        LimitResetStatusStore.save(["a": fresh, "b": old], to: defaults, now: Self.readAt)
        #expect(LimitResetStatusStore.load(from: defaults) == ["a": fresh])
        LimitResetStatusStore.save([:], to: defaults, now: Self.readAt)
        #expect(defaults.object(forKey: LimitResetStatusStore.defaultsKey) == nil)
    }

    @MainActor
    @Test("views' copy follows the poller's at once while a display is awake, and once on wake")
    func boardFollowsTheGate() {
        let center = NotificationCenter()
        var allAsleep = false
        let gate = ViewRefreshGate(center: center, allDisplaysAsleep: { allAsleep }, log: { _ in })
        let board = LimitResetStatusBoard(gate: gate)
        gate.displaysReported(asleep: false)
        let one = Self.status([Self.grant(.weekly, left: 1)])
        let two = Self.status([Self.grant(.weekly, left: 2)])

        board.record(one, account: "a")
        #expect(board.statuses == ["a": one])
        #expect(board.dashboardStatuses == ["a": one])

        allAsleep = true
        gate.displaysReported(asleep: true)
        board.record(two, account: "a")
        board.record(one, account: "b")
        #expect(board.statuses == ["a": two, "b": one])
        #expect(board.dashboardStatuses == ["a": one], "held while every display sleeps")

        allAsleep = false
        gate.displaysReported(asleep: false)
        #expect(board.dashboardStatuses == ["a": two, "b": one])

        board.record(nil, account: "a")
        #expect(board.dashboardStatuses == ["b": one])
        board.replace(with: [:])
        #expect(board.statuses.isEmpty)
        #expect(board.dashboardStatuses.isEmpty)
    }
}
