import Foundation
import Testing
@testable import PacerCore
import PacerTestSandbox

@Suite("PostHog analytics: events, payload, scrubbing")
struct AnalyticsTests {

    private let context = AnalyticsPayload.Context(
        distinctId: "0D3C8A41-1F2B-4C5D-9E8F-0123456789AB", appVersion: "0.8.1", appBuild: "42",
        buildConfig: "release", macOS: "26.1")
    private let home = "/Users/alice"

    private func json(_ item: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: item, options: [.sortedKeys])
        return String(decoding: data, as: UTF8.self)
    }

    // MARK: - Scrubbing fixture

    static let fakeAccountId = "7f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b"
    static let fakeEmail = "alice.smith@example.com"
    static let fakePath = "/Users/alice/Code/acme-secret/app.swift"
    static let fakeProjectDir = "-Users-alice-Code-acme-secret"
    static let fakeToken = "sk-ant-oat01-abcdefghijklmnopqrstuvwxyz0123456789"

    @Test("a fixture full of ids, paths, emails and tokens comes out clean")
    func fixtureClean() throws {
        let attributes: Telemetry.Attributes = [
            "settings.time_range": .string("30d"),
            "accounts.count": .int(2),
            "collections.count": .int(3),
            "note": .string("failed at \(Self.fakePath) for \(Self.fakeEmail)"),
            "account": .string(Self.fakeAccountId),
            "dir": .string("~/.claude/projects/\(Self.fakeProjectDir)/x.jsonl"),
            "auth": .string("Bearer \(Self.fakeToken)"),
            // Keys that name forbidden data are dropped whatever the value.
            "email": .string("anything"),
            "account_id": .string("anything"),
            "env.path": .string("anything"),
            "project": .string("anything"),
        ]
        let event = AnalyticsEvent.dailyCheckin(
            attributes: attributes,
            person: ["accounts.plans": .string("max_20x"), "org_id": .string(Self.fakeAccountId)],
            setOnce: ["install.first_seen": .string("2026-10-01")])
        let out = try json(AnalyticsPayload.item(event, context: context, home: home))
        for secret in [Self.fakeAccountId, Self.fakeEmail, "alice", "acme-secret", Self.fakeToken, "anything"] {
            #expect(!out.contains(secret), "leaked \(secret)")
        }
        let props = try #require(AnalyticsPayload.item(event, context: context, home: home)["properties"] as? [String: Any])
        for key in ["email", "account_id", "env.path", "project"] { #expect(props[key] == nil) }
        #expect(props["settings.time_range"] as? String == "30d")
        #expect(props["accounts.count"] as? Int == 2)
        #expect(props["collections.count"] as? Int == 3)
        #expect((props["$set"] as? [String: Any])?["org_id"] == nil)
        #expect((props["$set_once"] as? [String: Any])?["install.first_seen"] as? String == "2026-10-01")
    }

    @Test("every event carries the install id, version, build config and macOS")
    func context_() throws {
        let item = AnalyticsPayload.item(.menubarOpened(), context: context, home: home)
        #expect(item["event"] as? String == "menubar_opened")
        let props = try #require(item["properties"] as? [String: Any])
        #expect(props["distinct_id"] as? String == context.distinctId)
        #expect(props["build.config"] as? String == "release")
        #expect(props["$app_version"] as? String == "0.8.1")
        #expect(props["$os_version"] as? String == "26.1")
        #expect(props["$set"] == nil)
        // The event's own uuid and an ISO timestamp.
        #expect((item["uuid"] as? String).flatMap(UUID.init(uuidString:)) != nil)
        #expect((item["timestamp"] as? String)?.hasSuffix("Z") == true)
    }

    // MARK: - Constructors take vocabulary, not free text

    @Test("unknown names become other; free text is tokenized")
    func vocabulary() {
        #expect(AnalyticsEvent.tabViewed(tab: "history", dwellSeconds: 12).properties["tab"] == .string("history"))
        #expect(AnalyticsEvent.tabViewed(tab: "/Users/alice", dwellSeconds: 1).properties["tab"] == .string("other"))
        #expect(AnalyticsEvent.shortcutRun(intent: "GetUsageIntent").properties["intent"] == .string("GetUsageIntent"))
        #expect(AnalyticsEvent.shortcutRun(intent: "Evil intent").properties["intent"] == .string("other"))
        #expect(AnalyticsVocabulary.token("Hello World/x") == "hello_world_x")
        #expect(AnalyticsPayload.cleanString("in ~/Code/acme/x and /Volumes/Ext/acme, 50/50 via /v1/snapshot") == "in <path> and <path> 50/50 via /v1/snapshot")
        #expect(AnalyticsVocabulary.version("0.8.1") == "0.8.1")
        #expect(AnalyticsVocabulary.version("0.8.1 (alice)") == "other")
        #expect(AnalyticsEvent.updateInstalled(from: "0.8.0", to: "0.8.1").properties["to_version"] == .string("0.8.1"))
    }

    @Test("window keys are sent as their kind, never the account part")
    func windowKinds() {
        #expect(AnalyticsVocabulary.windowKind("five_hour") == "five_hour")
        #expect(AnalyticsVocabulary.windowKind("seven_day#\(Self.fakeAccountId)") == "seven_day")
        #expect(AnalyticsVocabulary.windowKind("seven_day_opus") == "scoped")
    }

    @Test("durations are coarse")
    func coarse() {
        #expect(AnalyticsEvent.coarseSeconds(12.4) == 12)
        #expect(AnalyticsEvent.coarseSeconds(134) == 130)
        #expect(AnalyticsEvent.coarseSeconds(3_629) == 3_600)
        #expect(AnalyticsEvent.coarseSeconds(-1) == 0)
        #expect(AnalyticsEvent.coarseSeconds(10 * 86_400) == 86_400)
    }

    @Test("every event name is snake_case")
    func names() {
        for name in AnalyticsEventName.allCases {
            #expect(name.rawValue.allSatisfy { $0.isLowercase || $0 == "_" }, "\(name.rawValue)")
        }
    }

    // MARK: - Install id

    @Test("install id: reads Sentry's file, or creates one in its format")
    func installId() throws {
        let dir = TestSandbox.root.appendingPathComponent("ph-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: dir) }
        let created = try #require(AnalyticsIdentity.installId(in: dir))
        #expect(UUID(uuidString: created) != nil)
        #expect(AnalyticsIdentity.installId(in: dir) == created)
        try Data("SENTRY-ID\n".utf8).write(to: dir.appendingPathComponent("INSTALLATION"))
        #expect(AnalyticsIdentity.installId(in: dir) == "SENTRY-ID")
    }
}

@Suite("PostHog analytics: widgets, settings")
struct AnalyticsMappingTests {

    // MARK: - Widget inventory

    @Test("widget inventory: kind, family, config as our own words")
    func widgetInventory() {
        let items = [
            WidgetInventory.Item(kind: WidgetKinds.paceChart, family: "systemMedium", fields: [
                "primary_window": WidgetInventory.windowField("five_hour"),
                "secondary_window": WidgetInventory.windowField("seven_day_opus#7f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b"),
                "account": "7f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b",
            ]),
            WidgetInventory.Item(kind: WidgetKinds.topProjects, family: "systemLarge", fields: [
                "range": WidgetInventory.rangeField("days7"), "pinned_project": "true",
            ]),
            WidgetInventory.Item(kind: "SomethingElse", family: "systemSmall"),
        ]
        let event = WidgetInventory.event(items, refreshes: [WidgetKinds.paceChart: 12])
        #expect(event.name == "widget_inventory")
        #expect(event.properties["count"] == .int(3))
        guard case .list(let list) = event.properties["widgets"] else { Issue.record("no list"); return }
        let first = list.first { if case .object(let o) = $0 { o["kind"] == .string(WidgetKinds.paceChart) } else { false } }
        guard case .object(let chart) = first else { Issue.record("no chart"); return }
        #expect(chart["primary_window"] == .string("five_hour"))
        #expect(chart["secondary_window"] == .string("scoped"))
        #expect(chart["account"] == nil)
        #expect(event.properties["refreshes.PaceChart"] == .int(12))
        #expect(event.set["widgets.count"] == .int(3))
        #expect(event.set["widgets.kinds"] == .string("PaceChart+TopProjects+other"))
        #expect(WidgetInventory.personProperties([])["widgets.kinds"] == .string("none"))
        #expect(WidgetInventory.windowField(nil) == "default")
        #expect(WidgetInventory.rangeField("days365") == "other")
    }

    @Test("widget tap URL round-trips; other URLs are not taps")
    func widgetTapURL() throws {
        let url = try #require(WidgetTapURL.make(kind: WidgetKinds.paceGauges, family: "systemSmall"))
        #expect(url.absoluteString == "pacer://widget?kind=PaceGaugesWidget&family=systemSmall")
        let tap = try #require(WidgetTapURL.parse(url))
        #expect(tap.kind == WidgetKinds.paceGauges && tap.family == "systemSmall")
        #expect(WidgetTapURL.parse(URL(string: "https://example.com/widget?kind=x")!) == nil)
        let e = AnalyticsEvent.widgetTapped(kind: "Evil", family: "systemSmall")
        #expect(e.properties["kind"] == .string("other"))
    }

    @Test("a pressed notice is what the engine opens, and no widget's tap")
    func noticeURL() throws {
        let engine = URL(fileURLWithPath: #filePath)
            .appending(path: "../../../../core/crates/platform-native/src/notices/mac.rs").standardizedFileURL
        #expect(try String(contentsOf: engine, encoding: .utf8).contains("\"\(NoticeURL.address)\""))
        let url = try #require(URL(string: NoticeURL.address))
        #expect(NoticeURL.isIt(url) && WidgetTapURL.parse(url) == nil)
        let tap = try #require(WidgetTapURL.make(kind: WidgetKinds.paceGauges, family: "systemSmall"))
        #expect(!NoticeURL.isIt(tap))
    }

    @Test("refresh counts are timeline grants only, in the day")
    func refreshCounts() {
        let at = Date(timeIntervalSince1970: 1_790_000_000)
        let entries = [
            WidgetRefreshLog.Entry(at: at, event: .timeline, kind: "A", family: "systemSmall", next: nil),
            WidgetRefreshLog.Entry(at: at, event: .snapshot, kind: "A", family: "systemSmall", next: nil),
            WidgetRefreshLog.Entry(at: at.addingTimeInterval(-90_000), event: .timeline, kind: "A", family: "systemSmall", next: nil),
        ]
        #expect(WidgetInventory.refreshCounts(entries, since: at.addingTimeInterval(-10), until: at.addingTimeInterval(10)) == ["A": 1])
    }

    // MARK: - Settings and controls

    @Test("settings: bools and fixed sets send a value; numbers and unknowns do not")
    func settingsDiff() throws {
        let holder = TestDefaults(prefix: "analytics")
        defer { holder.cleanup() }
        let s = holder.defaults
        let before = AnalyticsSettings.snapshot(s)
        s.set(false, forKey: PacerPreferenceKeys.keepCounting)
        s.set("30d", forKey: "pacer.history.range")
        s.set("7f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b", forKey: UsageScope.key)
        s.set("icon,scoped_pct:opus,five_hour_pct", forKey: PacerPreferenceKeys.menuBarChips)
        let events = AnalyticsSettings.changes(from: before, to: AnalyticsSettings.snapshot(s))
        func find(_ key: String, _ name: String) -> AnalyticsEvent? {
            events.first { $0.properties[key] == .string(name) }
        }
        #expect(find("setting", "keep_counting")?.properties["value"] == .string("false"))
        #expect(find("setting", "menu_bar_chips")?.properties["value"] == .string("five_hour_pct,icon,scoped"))
        let range = try #require(find("control", "range"))
        #expect(range.name == "control_changed" && range.properties["card"] == .string("history"))
        #expect(range.properties["value"] == .string("30d"))
        #expect(find("control", "account_scope")?.properties["value"] == .string("one"))
        #expect(events.count == 4)
        #expect(!events.contains { "\($0)".contains("7f1e2d3c") })
        // Nothing changed: nothing sent.
        #expect(AnalyticsSettings.changes(from: AnalyticsSettings.snapshot(s), to: AnalyticsSettings.snapshot(s)).isEmpty)
    }

    @Test("settings audit: detail-sheet sorts change without leaking paths")
    func auditAdditions() throws {
        let holder = TestDefaults(prefix: "analytics-audit")
        defer { holder.cleanup() }
        let s = holder.defaults
        let before = AnalyticsSettings.snapshot(s)
        s.set("cost", forKey: "pacer.dayDetail.projectsSort")
        s.set(true, forKey: "pacer.dayDetail.projectsSortDescending")
        s.set("/Users/alice/x", forKey: "pacer.projectDetail.modelsSort")
        let events = AnalyticsSettings.changes(from: before, to: AnalyticsSettings.snapshot(s))
        #expect(events.count == 3)
        let sort = events.first { $0.properties["card"] == .string("day_detail_projects") && $0.properties["control"] == .string("sort") }
        #expect(sort?.properties["value"] == .string("cost"))
        let desc = events.first { $0.properties["control"] == .string("descending") }
        #expect(desc?.properties["value"] == .string("true"))
        #expect(events.first { $0.properties["card"] == .string("project_detail_models") }?.properties["value"] == .string("other"))
        #expect(!"\(events)".contains("alice"))
    }

    @Test func aSettingChangedWhileUsageDataWasOffIsNeverSent() {
        guard let watched = AnalyticsSettings.watched.first else {
            Issue.record("no watched settings")
            return
        }
        let before = [watched.key: "0"], after = [watched.key: "1"]
        // Changed while off, read while off.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: false, usageIsOn: false).isEmpty)
        // Changed while off, then Usage data turned on before the read.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: false, usageIsOn: true).isEmpty)
        // Turned off before the read.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: true, usageIsOn: false).isEmpty)
        // On throughout: sent, as before.
        #expect(AnalyticsSettings.changesToSend(from: before, to: after,
                                                usageWasOn: true, usageIsOn: true).count == 1)
    }

    @Test("menu bar chips: hidden when empty")
    func chips() {
        #expect(AnalyticsSettings.chipsSummary("") == "hidden")
        #expect(AnalyticsSettings.sendable("weird_style", policy: .fixed(AnalyticsSettings.iconStyles)) == "other")
        #expect(AnalyticsSettings.sendable("/Users/alice", policy: .identifier) == "other")
    }

    @Test("usage counters go to PostHog; health and performance counters stay with Sentry")
    func counterRouting() {
        #expect(CounterRouting.isUsage("ui.tab.history"))
        #expect(CounterRouting.isUsage("intent.GetUsageIntent"))
        #expect(!CounterRouting.isUsage("ui.click.delay.lt100"))
        #expect(!CounterRouting.isUsage("telemetry.capped.analytics"))
    }
}
