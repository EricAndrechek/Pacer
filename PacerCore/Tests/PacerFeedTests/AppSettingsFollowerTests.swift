import Foundation
import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

/// An engine's settings that the test changes, as `pacer config set` or a settings file would.
private final class EnginesSettings: Sendable {
    private let values = Mutex<[String: String]>([:])
    private let revision = Mutex(1)

    func set(_ name: String, _ value: String?) {
        values.withLock { $0[name] = value }
        revision.withLock { $0 += 1 }
    }

    func answer(_ request: FakeDaemon.Request) {
        if request.method == "PUT", request.path.hasPrefix("/v1/settings/") {
            let name = String(request.path.dropFirst("/v1/settings/".count))
            set(name, request.body)
            let now = revision.withLock { $0 }
            return request.answer(body: #"{"name":"\#(name)","here":false,"value":\#(request.body),"revision":\#(now)}"#)
        }
        guard request.path == "/v1/settings" else { return request.answer("404 Not Found", body: "{}") }
        let said = values.withLock { $0 }
        let settings = ["menubar", "telemetry.crashes", "telemetry.usage"].map { name in
            guard let value = said[name] else {
                let unsaid = name == "menubar" ? "{}" : "true"
                return #"{"name":"\#(name)","here":false,"value":\#(unsaid)}"#
            }
            return #"{"name":"\#(name)","here":false,"value":\#(value),"saidAt":"2026-12-01T10:00:00Z"}"#
        }
        let now = revision.withLock { $0 }
        request.answer(body: #"{"revision":\#(now),"settings":[\#(settings.joined(separator: ","))]}"#)
    }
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

    private static func rigged(mayWrite: Bool = true, before: (UserDefaults) -> Void = { _ in }) async -> Rigged {
        let said = EnginesSettings()
        let rig = Rig { said.answer($0) }
        let stores = AppSettingsFollower.Stores(mine: store("mine"), shared: store("shared"))
        before(stores.shared)
        let label = MenuBarLabelSettings(values: .atLaunch(copy: stores.mine, before: stores.shared))
        let turnedOn = Count()
        let follower = AppSettingsFollower(feed: rig.feed, label: label, stores: stores, mayWrite: mayWrite,
                                           switchesChanged: { on in if on { turnedOn.bump() } })
        await rig.start()
        return Rigged(rig: rig, said: said, label: label, stores: stores, follower: follower, crashesTurnedOn: turnedOn)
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
        #expect(Set(it.rig.daemon.changes) == [
            #"PUT /v1/settings/menubar {"chips":[{"show":"icon"},{"limit":"seven_day","show":"used"}],"icon":"ring"}"#,
            "PUT /v1/settings/telemetry.crashes false",
            "PUT /v1/settings/telemetry.usage true",
        ])
        #expect(await until { it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry) })
        #expect(it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
        // Until the engine has said them, nothing is sent: the copy is off.
        #expect(PacerPreferences.telemetryCrashes(from: it.stores.shared) == false)

        // The engine says it now, and that is what is drawn and kept.
        it.rig.changes.say("settings")
        #expect(await until { PacerPreferences.telemetryUsage(from: it.stores.shared) == true })
        #expect(PacerPreferences.telemetryCrashes(from: it.stores.shared) == false)
        #expect(it.label.values == had)
        #expect(MenuBarLabelSettings.Values.saved(in: it.stores.mine) == had)
        // Never more than once, whatever is said after.
        it.said.set("menubar", nil)
        it.rig.changes.say("settings")
        #expect(await until { it.label.values == .unsaid })
        await aMoment()
        #expect(it.rig.daemon.changes.count == 3)
        it.follower.stop()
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
        #expect(it.rig.daemon.changes.isEmpty)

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
}
