import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

/// An engine's settings that the test changes, as `pacer config set` or a settings file would. It
/// says the switches are off where nobody turned them until the app has said that it carried its
/// own, and on from then on, as the engine in the app does.
private final class EnginesSettings: Sendable {
    private let values = Mutex<[String: String]>([:])
    private let revision = Mutex(1)
    private let carried = Mutex(false)
    /// It takes no change, as one that is busy with something else for long.
    let refuses = Mutex(false)

    func set(_ name: String, _ value: String?) {
        values.withLock { $0[name] = value }
        revision.withLock { $0 += 1 }
    }

    func answer(_ request: FakeDaemon.Request) {
        if request.method == "PUT", request.path == "/v1/reports/carried" {
            carried.withLock { $0 = true }
            return request.answer(body: #"{"schemaVersion":1,"carried":true}"#)
        }
        if request.method == "PUT", request.path.hasPrefix("/v1/settings/") {
            if refuses.withLock({ $0 }) { return request.answer("500 Internal Server Error", body: "No.") }
            let name = String(request.path.dropFirst("/v1/settings/".count))
            set(name, request.body)
            let now = revision.withLock { $0 }
            return request.answer(body: #"{"name":"\#(name)","here":false,"value":\#(request.body),"revision":\#(now)}"#)
        }
        guard request.path == "/v1/settings" else { return request.answer("404 Not Found", body: "{}") }
        request.answer(body: read())
    }

    /// `/v1/settings` as it is now.
    func read() -> String {
        let said = values.withLock { $0 }
        let isCarried = carried.withLock { $0 }
        let settings = ["menubar", "telemetry.crashes", "telemetry.usage"].map { name in
            guard let value = said[name] else {
                let unsaid = name == "menubar" ? "{}" : "\(isCarried)"
                return #"{"name":"\#(name)","here":false,"value":\#(unsaid)}"#
            }
            return #"{"name":"\#(name)","here":false,"value":\#(value),"saidAt":"2026-12-01T10:00:00Z"}"#
        }
        let now = revision.withLock { $0 }
        return #"{"revision":\#(now),"settings":[\#(settings.joined(separator: ","))]}"#
    }
}

/// Settings as a read that began earlier has them.
private func settings(_ json: String) throws -> Settings {
    let decoder = JSONDecoder()
    decoder.dateDecodingStrategy = .iso8601
    return try decoder.decode(Settings.self, from: Data(json.utf8))
}

@MainActor
@Suite("The settings the app draws and checks, from the engine")
struct AppSettingsFollowerTests {
    private static func store(_ name: String) -> UserDefaults {
        UserDefaults(suiteName: TestSandbox.path + "follower-\(name)-\(UUID().uuidString)")!
    }

    private struct Rigged {
        let rig: Rig
        let said: EnginesSettings
        let label: MenuBarLabelSettings
        let stores: AppSettingsFollower.Stores
        let follower: AppSettingsFollower
        let crashesTurnedOn: Count
    }

    final class Count: Sendable {
        private let n = Mutex(0)
        func bump() { n.withLock { $0 += 1 } }
        var value: Int { n.withLock { $0 } }
    }

    private static func rigged(mayWrite: Bool = true, drawsLook: Bool = true,
                               stores: AppSettingsFollower.Stores? = nil, said: EnginesSettings = EnginesSettings(),
                               before: (UserDefaults) -> Void = { _ in }) async -> Rigged {
        let rig = Rig { said.answer($0) }
        let stores = stores ?? AppSettingsFollower.Stores(mine: store("mine"), shared: store("shared"))
        before(stores.shared)
        let label = MenuBarLabelSettings(values: .atLaunch(copy: stores.mine, before: stores.shared))
        let turnedOn = Count()
        let follower = AppSettingsFollower(feed: rig.feed, label: label, stores: stores, mayWrite: mayWrite,
                                           drawsLook: drawsLook,
                                           switchesChanged: { on in if on { turnedOn.bump() } })
        await rig.start()
        return Rigged(rig: rig, said: said, label: label, stores: stores, follower: follower, crashesTurnedOn: turnedOn)
    }

    private func copy(_ it: Rigged) -> (crashes: Bool?, usage: Bool?) {
        (PacerPreferences.telemetryCrashes(from: it.stores.shared), PacerPreferences.telemetryUsage(from: it.stores.shared))
    }

    @Test("The first start carries what this Mac had, once, and draws it all along")
    func carries() async throws {
        let it = await Self.rigged { shared in
            shared.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
            shared.set("ring_fill", forKey: PacerPreferenceKeys.menuBarIconStyle)
            shared.set(false, forKey: PacerPreferenceKeys.telemetryCrashReports)
        }
        let had = it.label.values
        #expect(had.chips == "icon,seven_day_pct" && had.iconStyle == "ring_fill")
        it.follower.start()
        #expect(await until { it.rig.daemon.changes.count == 3 })
        // Usage data nobody turned: nothing is said for them.
        #expect(Set(it.rig.daemon.changes) == [
            #"PUT /v1/settings/menubar {"chips":[{"show":"icon"},{"limit":"seven_day","show":"used"}],"icon":"ring"}"#,
            "PUT /v1/settings/telemetry.crashes false",
            "PUT /v1/reports/carried",
        ])
        #expect(it.rig.daemon.changes.last == "PUT /v1/reports/carried")
        #expect(await until { it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry) })
        #expect(it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
        // Once carried, what nobody turned holds: on, as decided. Crash reports never were.
        #expect(await until { self.copy(it).usage == true })
        #expect(copy(it).crashes == false)
        #expect(it.crashesTurnedOn.value == 0)

        // The engine says it now, and that is what is drawn and kept.
        it.rig.changes.say("settings")
        await aMoment()
        #expect(copy(it).crashes == false && copy(it).usage == true)
        #expect(it.label.values == had)
        #expect(MenuBarLabelSettings.Values.saved(in: it.stores.mine) == had)
        // Never more than once, whatever is said after. That it was carried is said at each read,
        // for an engine whose data is new.
        it.said.set("menubar", nil)
        it.rig.changes.say("settings")
        #expect(await until { it.label.values == .unsaid })
        await aMoment()
        #expect(it.rig.daemon.changes.filter { $0 != "PUT /v1/reports/carried" }.count == 2)
        it.follower.stop()
    }

    /// Before the engine has heard that the app carried its switches it says both are off, and the
    /// copy that the app's sends read says so too: nothing leaves for somebody who said no before.
    @Test("Nothing is sent before the carry, and nothing nobody turned is written as said")
    func nothingBeforeTheCarry() async throws {
        let it = await Self.rigged()
        // A read before the carry, as the first one is.
        let first = try settings(it.said.read())
        it.follower.heard(first)
        #expect(copy(it).crashes == false && copy(it).usage == false)
        it.follower.start()
        #expect(await until { it.rig.daemon.changes.contains("PUT /v1/reports/carried") })
        #expect(!it.rig.daemon.changes.contains { $0.contains("telemetry") })
        #expect(await until { self.copy(it).crashes == true && self.copy(it).usage == true })
        #expect(it.crashesTurnedOn.value == 1)
        it.follower.stop()
    }

    @Test("A switch turned off is off at once, and a read from before does not turn it back on")
    func offAtOnce() async throws {
        let it = await Self.rigged()
        it.follower.start()
        #expect(await until { self.copy(it).usage == true })
        let before = try settings(it.said.read())
        it.follower.turn(.telemetryUsage, false)
        // Before the engine has answered.
        #expect(copy(it).usage == false && copy(it).crashes == true)
        #expect(!it.follower.shows(.telemetryUsage, in: before))
        // A read that was on its way when it was turned lands now.
        it.follower.heard(before)
        #expect(copy(it).usage == false)
        #expect(await until { it.rig.daemon.changes.contains("PUT /v1/settings/telemetry.usage false") })
        await aMoment()
        it.follower.heard(before)
        #expect(copy(it).usage == false)
        #expect(!it.follower.shows(.telemetryUsage, in: before))
        // Turned on again at a terminal, it is on here too.
        it.said.set("telemetry.usage", "true")
        it.rig.changes.say("settings")
        #expect(await until { self.copy(it).usage == true })
        #expect(it.stores.mine.stringArray(forKey: PacerPreferenceKeys.telemetryOffUnsent) == [])
        it.follower.stop()
    }

    @Test("Off holds while the engine takes no change, across a quit, and is sent before an on is believed")
    func offWhileTheEngineRefuses() async throws {
        let said = EnginesSettings()
        let it = await Self.rigged(said: said)
        it.follower.start()
        #expect(await until { self.copy(it).crashes == true })
        said.refuses.withLock { $0 = true }
        it.follower.turn(.telemetryCrashes, false)
        #expect(copy(it).crashes == false)
        #expect(await until { it.follower.trouble == AppSettingsFollower.heldHere })
        #expect(it.stores.mine.stringArray(forKey: PacerPreferenceKeys.telemetryOffUnsent) == ["telemetry.crashes"])
        // The engine still says on, as nobody turned it there.
        it.rig.changes.say("settings")
        await aMoment()
        #expect(copy(it).crashes == false)
        it.follower.stop()

        // The next launch, with an engine that takes it.
        said.refuses.withLock { $0 = false }
        let next = await Self.rigged(stores: it.stores, said: said)
        let now = try settings(said.read())
        #expect(!next.follower.shows(.telemetryCrashes, in: now))
        next.follower.start()
        #expect(await until { next.rig.daemon.changes.contains("PUT /v1/settings/telemetry.crashes false") })
        next.rig.changes.say("settings")
        #expect(await until {
            next.stores.mine.stringArray(forKey: PacerPreferenceKeys.telemetryOffUnsent) == []
        })
        #expect(copy(next).crashes == false)
        #expect(next.crashesTurnedOn.value == 0)
        next.follower.stop()
    }

    @Test("What the engine has is drawn and checked, and the old keys are not carried over it")
    func follows() async throws {
        let it = await Self.rigged { shared in
            shared.set("today_cost", forKey: PacerPreferenceKeys.menuBarChips)
            shared.set(true, forKey: PacerPreferenceKeys.telemetryCrashReports)
        }
        it.said.set("menubar", #"{"chips":[{"show":"icon"}],"icon":"dot"}"#)
        it.said.set("telemetry.crashes", "false")
        it.said.set("telemetry.usage", "true")
        it.follower.start()
        #expect(await until { it.label.values.iconStyle == "dot" })
        #expect(it.label.values.chips == "icon")
        #expect(PacerPreferences.telemetryCrashes(from: it.stores.shared) == false)
        #expect(PacerPreferences.telemetryUsage(from: it.stores.shared) == true)
        await aMoment()
        #expect(Set(it.rig.daemon.changes) == ["PUT /v1/reports/carried"])

        // `pacer telemetry crashes on` at a terminal.
        it.said.set("telemetry.crashes", "true")
        it.rig.changes.say("settings")
        #expect(await until { PacerPreferences.telemetryCrashes(from: it.stores.shared) == true })
        #expect(it.crashesTurnedOn.value == 1)
        it.follower.stop()
    }

    @Test("A no holds while every display sleeps; what the label draws waits for somebody to see it")
    func asleep() async throws {
        let it = await Self.rigged()
        it.said.set("menubar", #"{"icon":"dot"}"#)
        it.said.set("telemetry.crashes", "true")
        it.said.set("telemetry.usage", "true")
        it.follower.start()
        #expect(await until { it.label.values.iconStyle == "dot" })

        it.rig.sleep()
        // `pacer telemetry off`, and a new look, in the night.
        it.said.set("telemetry.crashes", "false")
        it.said.set("telemetry.usage", "false")
        it.said.set("menubar", #"{"icon":"gauge"}"#)
        it.rig.changes.say("settings")
        #expect(await until { PacerPreferences.telemetryUsage(from: it.stores.shared) == false })
        #expect(PacerPreferences.telemetryCrashes(from: it.stores.shared) == false)
        // The copy is kept at once, for the next launch; the label is not drawn again yet.
        #expect(MenuBarLabelSettings.Values.saved(in: it.stores.mine)?.iconStyle == "gauge_needle")
        await aMoment()
        #expect(it.label.values.iconStyle == "dot")

        it.rig.wake()
        #expect(await until { it.label.values.iconStyle == "gauge_needle" })
        it.follower.stop()
    }

    @Test("Beside the person's Pacer it reads and draws, and writes nothing")
    func diagnostic() async throws {
        let it = await Self.rigged(mayWrite: false) { shared in
            shared.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        }
        it.said.set("menubar", #"{"icon":"dot"}"#)
        it.follower.start()
        #expect(await until { it.label.values.iconStyle == "dot" })
        await aMoment()
        #expect(it.rig.daemon.changes.isEmpty)
        #expect(MenuBarLabelSettings.Values.saved(in: it.stores.mine) == nil)
        #expect(PacerPreferences.telemetryCrashes(from: it.stores.shared) == nil)
        #expect(!it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
        it.follower.stop()
    }

    @Test("Where somebody else chooses the label's look, as the README's pictures do, it is left alone")
    func picturesChooseTheLook() async throws {
        let it = await Self.rigged(drawsLook: false)
        let before = it.label.values
        it.said.set("menubar", #"{"icon":"dot"}"#)
        it.follower.start()
        #expect(await until { MenuBarLabelSettings.Values.saved(in: it.stores.mine)?.iconStyle == "dot" })
        await aMoment()
        #expect(it.label.values == before)
        it.follower.stop()
    }
}
