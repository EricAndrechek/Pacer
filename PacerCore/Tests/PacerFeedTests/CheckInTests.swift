import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import Testing
@testable import PacerFeed

@Suite("The daily check-in")
struct CheckInTests {

    private static func defaults() -> UserDefaults {
        UserDefaults(suiteName: TestSandbox.path + "check-in-\(UUID().uuidString)")!
    }

    // MARK: - What the daemon says

    private static func account(_ id: String, _ tier: String, _ limits: String) -> String {
        """
        {"id":"\(id)","label":"Acme \(id)","displayName":"Acme \(id)","isActive":\(id == "a"),
        "unattributed":\(tier.isEmpty),"rateLimitTier":"\(tier)","subscriptionType":"Team Plan",
        "organizationName":"Globex","limits":{\(limits)}}
        """
    }

    private static func reading(_ window: String, _ percent: Double) -> String {
        """
        {"at":"2026-10-14T20:00:00Z","resetsAt":"2026-10-19T15:00:00Z","source":"oauth",
        "usedPercent":\(percent),"window":"\(window)"}
        """
    }

    private static func readings(_ all: [String]) -> String {
        """
        {"generatedAt":"2026-10-15T20:00:00Z","from":"2026-10-14T00:00:00Z","windows":[],
        "readings":[\(all.joined(separator: ","))]}
        """
    }

    private static let store = """
        {"bytes":1500000000,"isRead":true,"transcripts":{"files":1200,"bytes":6000000000},
        "import":{"version":"1.0.0","beganAt":"2026-10-15T19:00:00Z","endedAt":"2026-10-15T19:30:00Z","isWhole":true}}
        """

    private static let setUp = """
        {"limits":{"on":true},"agents":{"on":false},"statuslineStep":true,"changes":[],"byHand":[]}
        """

    private static let everything: [String: String] = [
        "/v1/accounts": """
            {"generatedAt":"2026-10-15T20:00:00Z","accounts":[
            \(account("a", "default_claude_max_20x", #""fiveHourPercent":1,"sevenDayPercent":2"#)),
            \(account("b", "default_claude_max_5x", #""sevenDayPercent":2"#)),
            \(account("nobody", "", ""))]}
            """,
        "/v1/usage": Say.usage([
            Say.row(#""model":"claude-opus-5-5""#, output: 40_000_000),
            Say.row(#""model":"claude-haiku-4-5""#, output: 2_000_000),
            Say.row(#""model":"claude-sonnet-5""#, output: 0),
        ]),
        "/v1/limits/readings?account=a": readings([
            reading("five_hour", 100), reading("five_hour", 3), reading("seven_day", 61), reading("weekly_scoped|Fable|", 99),
        ]),
        "/v1/limits/readings?account=b": readings([reading("seven_day", 72)]),
        "/v1/store": store,
    ]

    /// `answers` is by path. What is not in it is an error.
    private func answers(_ answers: [String: String], setUp: String? = setUp) async throws -> Asked<CheckInAnswers> {
        let settings = try Recorded.text("settings.json")
        let collections = try Recorded.text("collections.json")
        return try await Asked({ request in
            var all = answers
            if !all.isEmpty { all.merge(["/v1/settings": settings, "/v1/collections": collections]) { own, _ in own } }
            let path = String(request.path.prefix { $0 != "?" })
            let account = ["a", "b"].first { request.path.contains("account=\($0)") }.map { "?account=\($0)" } ?? ""
            guard let body = all[path + account] else { return request.answer("500 Error", body: "{}") }
            request.answer(body: body)
        }, { client in
            await CheckInAnswers(of: "2026-10-14", client) {
                guard let setUp else { throw PacerProgramError.missing }
                return try Recorded.read(setUp)
            }
        })
    }

    private static let noSkill = OldSkill(claude: TestSandbox.root.appending(path: "no-claude"))

    @Test func everyAnswerIsInWordsAndBands() async throws {
        let asked = try await answers(Self.everything)
        let fields = asked.value.fields(oldHistory: true, oldSkill: Self.noSkill)
        let expected: Telemetry.Attributes = [
            "accounts.count": .int(2), "accounts.plans": .string("max_20x+max_5x"),
            "accounts.tier.default_claude_max_20x": .int(1), "accounts.tier.default_claude_max_5x": .int(1),
            "accounts.subscription.team_plan": .int(2),
            "collections.count": .int(2),
            "settings.api_server_on": .bool(false), "settings.notifications_on": .bool(true),
            "settings.notify_daily_cost_on": .bool(false), "settings.notify_reset_on": .bool(false),
            "settings.notify_global_reset_on": .bool(true), "settings.notify_daily_summary_on": .bool(false),
            "settings.skill_delivery": .string("none"),
            "usage.five_hour.peak_band": .int(TelemetryBands.percentBand(100)), "usage.five_hour.hit_100": .bool(true),
            "usage.seven_day.peak_band": .int(TelemetryBands.percentBand(72)), "usage.seven_day.hit_100": .bool(false),
            "usage.models_used": .int(2), "usage.tokens_magnitude": .string(TelemetryBands.magnitude(42_000_000)),
            "env.store_mb_bucket": .int(TelemetryBands.megabytesBucket(bytes: 1_500_000_000)),
            "env.transcript_files_bucket": .int(TelemetryBands.countBucket(1_200)),
            "storage.database_size_band": .string("1_5gb"), "storage.transcript_count_band": .string("1k_5k"),
            "storage.transcript_size_band": .string("5_20gb"), "storage.transcript_avg_size_band": .string("1_5mb"),
            "setup.old_history": .string("whole"), "setup.readings_plugin": .bool(true),
            "setup.agents_plugin": .bool(false), "setup.statusline_step": .bool(true),
        ]
        for key in Set(fields.keys).union(expected.keys) { #expect(fields[key] == expected[key], "\(key)") }
        // Of yesterday, whole.
        #expect(asked.questions.filter { $0.contains("from=2026-10-14") && $0.contains("to=2026-10-14") }.count == 3)
    }

    /// One after the other is an error, and the rest is there.
    @Test(arguments: everything.keys.sorted())
    func whatFailsIsLeftOut(_ path: String) async throws {
        var said = Self.everything
        said[path] = nil
        let whole = try await answers(Self.everything).value.fields(oldHistory: false, oldSkill: Self.noSkill)
        let fields = try await answers(said).value.fields(oldHistory: false, oldSkill: Self.noSkill)
        let gone = Set(whole.keys).subtracting(fields.keys)
        let prefixes = switch path {
        case "/v1/accounts": ["accounts.", "usage.five_hour.", "usage.seven_day."]
        case "/v1/usage": ["usage.models_used", "usage.tokens_magnitude"]
        case "/v1/store": ["env.store", "env.transcript", "storage.", "setup.old_history"]
        default: ["usage.five_hour.", "usage.seven_day."]
        }
        #expect(!gone.isEmpty)
        #expect(gone.allSatisfy { key in prefixes.contains { key.hasPrefix($0) } }, "\(gone)")
        #expect(gone == Set(whole.keys.filter { key in prefixes.contains { key.hasPrefix($0) } }))
    }

    @Test func withoutDaemonAndProgramThereIsNothingAndItIsSentAllTheSame() async throws {
        let answers = try await answers([:], setUp: nil).value
        #expect(answers.fields(oldHistory: true, oldSkill: Self.noSkill).isEmpty)
    }

    /// Anthropic has plans without it. The peaks of one that has none are no zero.
    @Test func aWindowThatNoAccountHasIsNotThere() async throws {
        var said = Self.everything
        said["/v1/accounts"] = """
            {"generatedAt":"2026-10-15T20:00:00Z","accounts":[
            \(Self.account("b", "default_claude_max_5x", #""sevenDayPercent":2"#))]}
            """
        let fields = try await answers(said).value.fields(oldHistory: false, oldSkill: Self.noSkill)
        #expect(fields["usage.five_hour.hit_100"] == nil)
        #expect(fields["usage.seven_day.hit_100"] == .bool(false))
    }

    @Test(arguments: [
        (false, nil, "none"), (true, nil, "waiting"),
        (true, #""doing":"Reading","isWhole":false"#, "running"),
        (true, #""isWhole":false"#, "broken_off"),
        (true, #""endedAt":"2026-10-15T19:30:00Z","isWhole":false,"trouble":"/Users/alice/x is damaged""#, "not_whole"),
        (false, #""endedAt":"2026-10-15T19:30:00Z","isWhole":true"#, "whole"),
    ] as [(Bool, String?, String)])
    func howTheOldHistoryWentIsAWord(_ isThere: Bool, _ last: String?, _ word: String) throws {
        let last: Store.Import? = try last.map {
            try Recorded.read(#"{"version":"1.0.0","beganAt":"2026-10-15T19:00:00Z",\#($0)}"#)
        }
        #expect(CheckInAnswers.oldHistory(isThere: isThere, last) == word)
    }

    // MARK: - What the app knows

    @Test func whatSomebodyChoseIsCountedWhereItNamesAModel() {
        let store = Self.defaults()
        var menuBar = MenuBarLabelSettings.Values.unsaid
        menuBar.chips = "icon,scoped_pct:Fable,today_cost,account_pct:acme|seven_day"
        menuBar.iconStyle = "ring_fill"
        store.set("/Users/alice/secret", forKey: PacerPreferenceKeys.timeRange)
        #expect(CheckIn.choices(store, menuBar: menuBar) == [
            "settings.menu_bar_chips": .string("icon,today_cost"), "settings.menu_bar_scoped_chips": .int(2),
            "settings.menu_bar_icon_style": .string("ring_fill"), "settings.time_range": .string("other"),
            "setup.state": .string(SetupState.now(in: store).rawValue),
        ])
        #expect(CheckIn.background(.needsApproval) == ["setup.background": .string("needs_approval")])
    }

    @Test func theDayOfTheInstallIsKept() {
        let store = Self.defaults()
        let first = Date(timeIntervalSince1970: 1_790_000_000)
        let new = CheckIn.install(store, now: first)
        #expect(new["install.age_days"] == .int(0))
        let later = CheckIn.install(store, now: first.addingTimeInterval(5 * 86_400))
        #expect(later["install.first_seen"] == new["install.first_seen"])
        #expect(later["install.age_days"] == .int(5))
    }

    @Test func launchesAreCountedOnce() {
        let store = Self.defaults()
        LaunchOrigin.login.record(store: store)
        LaunchOrigin.person.record(store: store)
        LaunchOrigin.person.record(store: store)
        let now = Date(timeIntervalSince1970: 1_790_000_000)
        func life() -> Telemetry.Attributes {
            CheckIn.life(store, launches: 3, uncleanExits: 1, launchedAt: now.addingTimeInterval(-9_000),
                         isLoginItem: true, sparkleChecked: now.addingTimeInterval(-7_300), now: now)
        }
        #expect(life() == [
            "lifecycle.restarts": .int(3), "lifecycle.unclean_exits": .int(1),
            "lifecycle.launches_login": .int(1), "lifecycle.launches_manual": .int(2),
            "lifecycle.uptime_hours": .double(2.5), "lifecycle.login_item": .bool(true),
            "lifecycle.sparkle_last_check_hours": .int(2),
        ])
        #expect(life()["lifecycle.launches_manual"] == .int(0))
    }

    @Test func theMacIsSaidWithoutAnyOfItsNames() throws {
        let home = TestSandbox.root.appending(path: "home-\(UUID().uuidString)")
        let logs = home.appending(path: "Library/Logs/Pacer")
        for folder in [logs, home.appending(path: ".claude")] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        try Data(count: 3_000_000).write(to: logs.appending(path: "acme.log"))
        let fields = CheckIn.mac(home: home, logs: logs, environment: ["CLAUDE_CONFIG_DIR": "/Users/alice/acme"])
        #expect(fields["env.has_dot_claude"] == .bool(true))
        #expect(fields["env.has_config_claude"] == .bool(false))
        #expect(fields["env.claude_config_dir_set"] == .bool(true))
        #expect(fields["storage.logs_size_band"] == .string("1_10mb"))
        #expect(!"\(fields)".contains("acme") && !"\(fields)".contains(home.path))
    }

    // MARK: - All of it

    private func whole() async throws -> CheckIn {
        let store = Self.defaults()
        let now = Date(timeIntervalSince1970: 1_790_000_000)
        let answers = try await answers(Self.everything).value
        return CheckIn(day: "2026-10-15", reason: .day, [
            CheckIn.choices(store, menuBar: .unsaid), CheckIn.background(.on), CheckIn.install(store, now: now),
            CheckIn.life(store, launches: 1, uncleanExits: 0, launchedAt: now, isLoginItem: true,
                         sparkleChecked: nil, now: now),
            CheckIn.mac(logs: TestSandbox.root.appending(path: "no-logs")),
            CheckIn.widgets([.init(kind: "TodayCost", family: "systemSmall", fields: [:])]),
            ["build.config": .string("release")],
            answers.fields(oldHistory: false, oldSkill: Self.noSkill),
        ], counters: ["ui.copy": 4])
    }

    @Test func everyLaterEventSaysWhatTheCheckInKnows() async throws {
        let checkIn = try await whole()
        for key in AnalyticsProfile.savedKeys { #expect(checkIn.attributes[key] != nil, "\(key)") }
        let event = checkIn.event(person: ["version": .string("1.0.0"), "accounts.count": .int(9)])
        #expect(event.set["accounts.count"] == .int(2))
        #expect(event.set["version"] == .string("1.0.0"))
        #expect(event.set["setup.background"] == .string("on"))
        #expect(event.set["counter.ui.copy"] == nil)
        #expect(event.setOnce.keys.sorted() == ["install.first_seen"])
        #expect(event.properties["counter.ui.copy"] == .int(4))
        #expect(event.properties["widgets.count"] == .int(1))
    }

    /// What names somebody is dropped on the way out by its key, and so would be one of these.
    @Test func everyFieldArrives() async throws {
        let checkIn = try await whole()
        let sent = AnalyticsPayload.clean(checkIn.event(person: [:]).properties, home: "/Users/alice")
        for key in checkIn.attributes.keys { #expect(sent[key] != nil, "\(key)") }
        #expect(checkIn.core.keys.sorted() == [
            "build.config", "checkin.day", "checkin.reason", "env.macos", "env.model", "env.model_name",
        ])
    }
}
