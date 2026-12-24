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
    private let saidAt = Mutex<[String: String]>([:])
    private let revision = Mutex(1)
    private let carried = Mutex(false)
    /// It takes no change, as one that is busy with something else for long.
    let refuses = Mutex(false)
    /// It refuses a menu bar that has a chip of an account, as one that does not know the account.
    let refusesAccounts = Mutex(false)
    /// It has no `menubar` setting, as an older engine.
    let hasNoMenuBar = Mutex(false)
    /// It answers no change at all, as one that is stuck.
    let isAway = Mutex(false)
    /// The first change of this path that comes waits until `letGo`.
    private let held = Mutex<String?>(nil)
    private let isLetGo = Mutex(false)

    /// As somebody said it, at a terminal or in a settings file; when, where it matters.
    func set(_ name: String, _ value: String?, at: Date? = nil) {
        values.withLock { $0[name] = value }
        saidAt.withLock { $0[name] = at.map { ISO8601DateFormatter().string(from: $0) } }
        revision.withLock { $0 += 1 }
    }

    func value(_ name: String) -> String? { values.withLock { $0[name] } }

    func hold(_ path: String) { held.withLock { $0 = path } }
    func letGo() { isLetGo.withLock { $0 = true } }

    func answer(_ request: FakeDaemon.Request) {
        if request.method == "PUT", request.path == "/v1/reports/carried" {
            carried.withLock { $0 = true }
            return request.answer(body: #"{"schemaVersion":1,"carried":true}"#)
        }
        if request.method == "PUT", request.path.hasPrefix("/v1/settings/") {
            if isAway.withLock({ $0 }) { return request.hangUp() }
            let isHeld = held.withLock { path in
                guard path == request.path else { return false }
                path = nil
                return true
            }
            while isHeld, !isLetGo.withLock({ $0 }) { usleep(5000) }
            if request.path.hasSuffix("/menubar") {
                if hasNoMenuBar.withLock({ $0 }) { return request.answer("404 Not Found", body: "{}") }
                if refusesAccounts.withLock({ $0 }), request.body.contains(#""account""#) {
                    return request.answer("400 Bad Request", body: "Unknown account acme.")
                }
            }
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
        let names = hasNoMenuBar.withLock { $0 } ? ["telemetry.crashes", "telemetry.usage"]
            : ["menubar", "telemetry.crashes", "telemetry.usage"]
        let settings = names.map { name in
            guard let value = said[name] else {
                let unsaid = name == "menubar" ? "{}" : "\(isCarried)"
                return #"{"name":"\#(name)","here":false,"value":\#(unsaid)}"#
            }
            let at = saidAt.withLock { $0[name] } ?? "2026-12-01T10:00:00Z"
            return #"{"name":"\#(name)","here":false,"value":\#(value),"saidAt":"\#(at)"}"#
        }
        let now = revision.withLock { $0 }
        return #"{"revision":\#(now),"settings":[\#(settings.joined(separator: ","))]}"#
    }
}

/// Programs that the follower ran, and whether they end well.
private final class Programs: Sendable {
    private let ran = Mutex<[[String]]>([])
    let work = Mutex(true)
    /// What a program that works does to the engine.
    let then = Mutex<(@Sendable () -> Void)?>(nil)

    var all: [[String]] { ran.withLock { $0 } }

    func run(_ words: [String]) -> Bool {
        ran.withLock { $0.append(words) }
        guard work.withLock({ $0 }) else { return false }
        then.withLock { $0 }?()
        return true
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
                               pause: Duration = .seconds(45), programs: Programs? = nil,
                               before: (UserDefaults) -> Void = { _ in },
                               program: AppSettingsFollower.Program? = nil) async -> Rigged {
        let rig = Rig { said.answer($0) }
        let stores = stores ?? AppSettingsFollower.Stores(mine: store("mine"), shared: store("shared"))
        before(stores.shared)
        let label = MenuBarLabelSettings(values: .atLaunch(copy: stores.mine, before: stores.shared))
        let turnedOn = Count()
        var program = program
        if let programs { program = { programs.run($0) } }
        let follower = AppSettingsFollower(feed: rig.feed, label: label, stores: stores, mayWrite: mayWrite,
                                           drawsLook: drawsLook, pause: pause, program: program,
                                           switchesChanged: { on in if on { turnedOn.bump() } })
        await rig.start()
        return Rigged(rig: rig, said: said, label: label, stores: stores, follower: follower, crashesTurnedOn: turnedOn)
    }

    private func copy(_ it: Rigged) -> (crashes: Bool?, usage: Bool?) {
        (PacerPreferences.telemetryCrashes(from: it.stores.shared), PacerPreferences.telemetryUsage(from: it.stores.shared))
    }

    /// The "offs" kept for the next launch, by name.
    private func unsent(_ stores: AppSettingsFollower.Stores) -> [String] {
        let key = PacerPreferenceKeys.telemetryOffUnsent
        return stores.mine.dictionary(forKey: key).map { $0.keys.sorted() } ?? stores.mine.stringArray(forKey: key) ?? []
    }

    private func changes(_ it: Rigged, of name: String) -> [String] {
        it.rig.daemon.changes.filter { $0.hasPrefix("PUT /v1/settings/\(name) ") }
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

    @Test("A menu bar that the engine refuses for an account it does not know is carried without those chips")
    func carriesWithoutRefusedChips() async throws {
        let said = EnginesSettings()
        said.refusesAccounts.withLock { $0 = true }
        let it = await Self.rigged(said: said) { shared in
            shared.set("icon,account_pct:acme|seven_day,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        }
        it.follower.start()
        #expect(await until { it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar) })
        #expect(changes(it, of: "menubar") == [
            #"PUT /v1/settings/menubar {"chips":[{"show":"icon"},{"account":"acme","limit":"seven_day","show":"used"},{"limit":"seven_day","show":"used"}]}"#,
            #"PUT /v1/settings/menubar {"chips":[{"show":"icon"},{"limit":"seven_day","show":"used"}]}"#,
        ])
        // The engine's is drawn from then on.
        #expect(await until { it.label.values.chips == "icon,seven_day_pct" })
        it.follower.stop()
    }

    @Test("A carry that fails is tried again in a while, and then the engine is followed")
    func carryIsRetried() async throws {
        let said = EnginesSettings()
        said.refuses.withLock { $0 = true }
        let it = await Self.rigged(said: said, pause: .milliseconds(50)) { shared in
            shared.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        }
        it.follower.start()
        await aMoment()
        #expect(!it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
        #expect(it.label.values.chips == "icon,seven_day_pct")
        said.refuses.withLock { $0 = false }
        #expect(await until { it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar) })
        it.follower.stop()
    }

    @Test("An engine with no menu bar setting is not asked for one, and the label keeps this Mac's look")
    func engineWithoutMenuBar() async throws {
        let said = EnginesSettings()
        said.hasNoMenuBar.withLock { $0 = true }
        let it = await Self.rigged(said: said) { shared in
            shared.set("icon,seven_day_pct", forKey: PacerPreferenceKeys.menuBarChips)
        }
        it.follower.start()
        #expect(await until { it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedTelemetry) })
        await aMoment()
        #expect(changes(it, of: "menubar").isEmpty)
        #expect(!it.stores.mine.bool(forKey: PacerPreferenceKeys.carriedMenuBar))
        #expect(it.label.values.chips == "icon,seven_day_pct")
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
        #expect(unsent(it.stores) == [])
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
        #expect(await until { it.follower.trouble == AppSettingsFollower.notStored })
        #expect(unsent(it.stores) == ["telemetry.crashes"])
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
        #expect(await until { self.unsent(next.stores) == [] })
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

    @Test("A no that an app before this one had is carried whatever the engine says, and a yes never is")
    func aNoIsCarriedAYesIsNot() async throws {
        let it = await Self.rigged { shared in
            shared.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
            shared.set(true, forKey: PacerPreferenceKeys.telemetryCrashReports)
        }
        // The engine has a yes from somewhere: dotfiles, a terminal. Nobody can say which came first.
        it.said.set("telemetry.usage", "true")
        it.follower.start()
        #expect(await until { it.rig.daemon.changes.contains("PUT /v1/reports/carried") })
        #expect(changes(it, of: "telemetry.usage") == ["PUT /v1/settings/telemetry.usage false"])
        // Crash reports were on in the older app, which is what holds where nobody said: not said.
        #expect(changes(it, of: "telemetry.crashes") == [])
        #expect(await until { self.copy(it).usage == false })
        #expect(copy(it).crashes == true)
        it.follower.stop()
    }

    @Test("A no of an app before this one is carried again where it says no again after that app ran")
    func aNoIsCarriedAgain() async throws {
        let said = EnginesSettings()
        let stores = AppSettingsFollower.Stores(mine: Self.store("mine"), shared: Self.store("shared"))
        stores.shared.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
        func run(_ carries: [String]) async {
            let it = await Self.rigged(stores: stores, said: said)
            it.follower.start()
            #expect(await until { it.rig.daemon.changes.contains("PUT /v1/reports/carried") })
            await aMoment()
            #expect(changes(it, of: "telemetry.usage") == carries)
            it.follower.stop()
        }
        await run(["PUT /v1/settings/telemetry.usage false"])
        // Turned on since, at a terminal: the older app still says what was carried, and that is
        // not carried again.
        said.set("telemetry.usage", "true")
        await run([])
        // That app ran again, and it was turned on there: a yes is not carried.
        stores.shared.set(true, forKey: PacerPreferenceKeys.telemetryUsageData)
        await run([])
        // And off there again.
        stores.shared.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
        await run(["PUT /v1/settings/telemetry.usage false"])
        #expect(said.value("telemetry.usage") == "false")
    }

    @Test("An off that the engine did not store is sent again in a while, with no setting changed")
    func anOffIsSentAgain() async throws {
        let said = EnginesSettings()
        let it = await Self.rigged(said: said, pause: .milliseconds(200))
        it.follower.start()
        #expect(await until { self.copy(it).crashes == true })
        said.refuses.withLock { $0 = true }
        it.follower.turn(.telemetryCrashes, false)
        #expect(await until { it.follower.trouble == AppSettingsFollower.notStored })
        said.refuses.withLock { $0 = false }
        let since = ContinuousClock.now
        #expect(await until { said.value("telemetry.crashes") == "false" })
        // Within a pause or two, and not only at whatever read comes next.
        #expect(ContinuousClock.now - since < .seconds(5))
        #expect(await until { self.unsent(it.stores) == [] && it.follower.trouble == nil })
        #expect(copy(it).crashes == false)
        it.follower.stop()
    }

    @Test("While the engine does not answer, the program turns it off; until it does, the line says so")
    func theProgramTurnsItOff() async throws {
        let said = EnginesSettings()
        let programs = Programs()
        programs.work.withLock { $0 = false }
        // As `pacerd telemetry usage off` does: the store has it.
        programs.then.withLock { $0 = { said.set("telemetry.usage", "false") } }
        let it = await Self.rigged(said: said, pause: .milliseconds(200), programs: programs)
        it.follower.start()
        #expect(await until { self.copy(it).usage == true })
        said.isAway.withLock { $0 = true }
        it.follower.turn(.telemetryUsage, false)
        #expect(copy(it).usage == false)
        #expect(await until { it.follower.trouble == AppSettingsFollower.heldHere && !programs.all.isEmpty })
        #expect(programs.all.first == ["telemetry", "usage", "off"])
        #expect(unsent(it.stores) == ["telemetry.usage"])
        // Tried again, by the program too, until it works.
        programs.work.withLock { $0 = true }
        #expect(await until { self.unsent(it.stores) == [] && it.follower.trouble == nil })
        #expect(programs.all.count >= 2 && Set(programs.all) == [["telemetry", "usage", "off"]])
        #expect(said.value("telemetry.usage") == "false")
        it.rig.changes.say("settings")
        await aMoment()
        #expect(copy(it).usage == false)
        it.follower.stop()
    }

    @Test("A program that does not end is stopped in its time, and the off stays said and is sent again")
    func aProgramThatHangsIsStopped() async throws {
        let said = EnginesSettings()
        let folder = TestSandbox.root.appending(path: "hangs-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let (ran, pids, go) = (folder.appending(path: "ran"), folder.appending(path: "pids"), folder.appending(path: "go"))
        // Stuck the first time, as on a store that another process holds; the next time it ends
        // well once the test lets it.
        let file = folder.appending(path: "pacerd")
        try """
            #!/bin/sh
            echo "$*" >> '\(ran.path)'
            if [ "$(wc -l < '\(ran.path)')" -gt 1 ]; then
              while [ ! -e '\(go.path)' ]; do sleep 0.05; done
              exit 0
            fi
            echo $$ >> '\(pids.path)'
            exec sleep 600
            """.write(to: file, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path)
        let stub = PacerProgram(file: file, environment: ["PATH": "/usr/bin:/bin"])
        let it = await Self.rigged(said: said, pause: .milliseconds(200),
                                   program: AppSettingsFollower.running(stub, within: .milliseconds(500)))
        it.follower.start()
        #expect(await until { self.copy(it).usage == true })
        said.isAway.withLock { $0 = true }
        it.follower.turn(.telemetryUsage, false)
        #expect(copy(it).usage == false)
        #expect(await until { it.follower.trouble == AppSettingsFollower.heldHere })
        // Stopped in its time, and the line stays while it is sent again.
        #expect(await until { (try? String(contentsOf: ran, encoding: .utf8))?.split(separator: "\n").count == 2 })
        let stuck = try String(contentsOf: pids, encoding: .utf8).split(separator: "\n").compactMap { pid_t($0) }
        #expect(stuck.count == 1 && stuck.allSatisfy { kill($0, 0) == -1 && errno == ESRCH })
        #expect(it.follower.trouble == AppSettingsFollower.heldHere)
        #expect(unsent(it.stores) == ["telemetry.usage"])
        #expect(copy(it).usage == false)
        // As `pacerd telemetry usage off` does once it ends: the store has it.
        said.set("telemetry.usage", "false")
        try Data().write(to: go)
        #expect(await until { self.unsent(it.stores) == [] && it.follower.trouble == nil })
        #expect(try String(contentsOf: ran, encoding: .utf8) == "telemetry usage off\ntelemetry usage off\n")
        #expect(copy(it).usage == false)
        it.follower.stop()
    }

    @Test("A switch turned while the older app's are carried is not carried over")
    func aClickDuringTheCarryHolds() async throws {
        let said = EnginesSettings()
        said.hold("/v1/settings/telemetry.crashes")
        let it = await Self.rigged(said: said) { shared in
            shared.set(false, forKey: PacerPreferenceKeys.telemetryCrashReports)
            shared.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
        }
        it.follower.start()
        #expect(await until { self.changes(it, of: "telemetry.crashes") == ["PUT /v1/settings/telemetry.crashes false"] })
        // While the first is on its way, somebody turns both on.
        it.follower.turn(.telemetryUsage, true)
        it.follower.turn(.telemetryCrashes, true)
        await aMoment()
        said.letGo()
        #expect(await until { it.rig.daemon.changes.contains("PUT /v1/reports/carried") })
        #expect(await until { said.value("telemetry.crashes") == "true" })
        await aMoment()
        #expect(said.value("telemetry.usage") == "true")
        #expect(said.value("telemetry.crashes") == "true")
        #expect(changes(it, of: "telemetry.usage") == ["PUT /v1/settings/telemetry.usage true"])
        #expect(changes(it, of: "telemetry.crashes").last == "PUT /v1/settings/telemetry.crashes true")
        it.follower.stop()
    }

    @Test("Turned off and on again, nothing is kept to be sent at the next launch")
    func offAndOnAgainKeepsNothing() async throws {
        let said = EnginesSettings()
        let it = await Self.rigged(said: said)
        it.follower.start()
        #expect(await until { self.copy(it).usage == true })
        said.refuses.withLock { $0 = true }
        it.follower.turn(.telemetryUsage, false)
        #expect(await until { it.follower.trouble != nil })
        it.follower.turn(.telemetryUsage, true)
        #expect(unsent(it.stores) == [])
        await aMoment()
        it.follower.stop()

        said.refuses.withLock { $0 = false }
        let next = await Self.rigged(stores: it.stores, said: said)
        next.follower.start()
        #expect(await until { next.rig.daemon.changes.contains("PUT /v1/reports/carried") })
        await aMoment()
        #expect(!next.rig.daemon.changes.contains("PUT /v1/settings/telemetry.usage false"))
        #expect(copy(next).usage == true)
        next.follower.stop()
    }

    @Test("An off kept for the next launch gives way to a later word of the engine's, and not to an earlier one")
    func aLaterWordWins() async throws {
        let said = EnginesSettings()
        let it = await Self.rigged(said: said)
        it.follower.start()
        #expect(await until { self.copy(it).usage == true })
        said.refuses.withLock { $0 = true }
        it.follower.turn(.telemetryUsage, false)
        it.follower.turn(.telemetryCrashes, false)
        #expect(await until { self.unsent(it.stores) == ["telemetry.crashes", "telemetry.usage"] })
        await aMoment()
        it.follower.stop()

        said.refuses.withLock { $0 = false }
        // After the click, at a terminal: `pacer telemetry usage on`. Crash reports were said on
        // long before it.
        said.set("telemetry.usage", "true", at: Date().addingTimeInterval(60))
        said.set("telemetry.crashes", "true")
        let next = await Self.rigged(stores: it.stores, said: said)
        next.follower.start()
        #expect(await until { said.value("telemetry.crashes") == "false" })
        #expect(await until { next.rig.daemon.changes.contains("PUT /v1/reports/carried") })
        await aMoment()
        #expect(!next.rig.daemon.changes.contains("PUT /v1/settings/telemetry.usage false"))
        #expect(unsent(next.stores) == [])
        #expect(copy(next).usage == true && copy(next).crashes == false)
        next.follower.stop()
    }
}
