import Foundation
@testable import PacerClient
import PacerCore
import PacerTestSandbox
import Synchronization
import Testing
@testable import PacerFeed

@Suite("The engine's switches follow the app's")
@MainActor
struct EngineSwitchesTests {

    /// `pacerd telemetry …`, with the switches that it keeps. Until the first word it has none.
    private final class Engine: Sendable {
        private let words = Mutex<[String]>([])
        private let failures = Mutex(0)
        let isSlow: Bool

        init(failing times: Int = 0, isSlow: Bool = false) {
            self.isSlow = isSlow
            failures.withLock { $0 = times }
        }

        var heard: [String] { words.withLock { $0 } }
        /// What the last word about each was.
        var now: [String: String] {
            heard.reduce(into: [:]) { now, said in
                let parts = said.split(separator: " ").map(String.init)
                now[parts[1]] = parts[2]
            }
        }

        func run(_ said: [String]) async throws -> PacerProgram.Ended {
            if isSlow { try await Task.sleep(for: .milliseconds(50)) }
            let fails = failures.withLock { left in left -= 1; return left >= 0 }
            if fails { return PacerProgram.Ended(code: 1, output: Data(), errors: "No room on the disk.") }
            words.withLock { $0.append(said.joined(separator: " ")) }
            return PacerProgram.Ended(code: 0, output: Data(), errors: "")
        }
    }

    @MainActor
    private final class Chosen { var crashes = true, usage = true }

    private func switches(_ chosen: Chosen, _ engine: Engine, pause: Duration = .seconds(60)) -> EngineSwitches {
        EngineSwitches(pause: pause, wanted: { (chosen.crashes, chosen.usage) }, run: { try await engine.run($0) })
    }

    @Test func eachLaunchSaysBothAndWhatIsOffFirst() async {
        let (chosen, engine) = (Chosen(), Engine())
        chosen.usage = false
        switches(chosen, engine).bring()
        #expect(await until { engine.heard.count == 2 })
        #expect(engine.heard == ["telemetry usage off", "telemetry crashes on"])
    }

    /// 0.9 had the same two, kept in the same place, and one that was turned off there stays off.
    @Test func afterAnUpdateTheyAreWhatTheyWereIn09() async {
        let store = UserDefaults(suiteName: TestSandbox.path + "switches-\(UUID().uuidString)")!
        store.set(false, forKey: PacerPreferenceKeys.telemetryUsageData)
        TelemetryConsent.migrate(store: store)
        let engine = Engine()
        EngineSwitches(
            wanted: {
                let consent = TelemetryConsent.state(store: store)
                return (consent.crashes, consent.usage)
            },
            run: { try await engine.run($0) }
        ).bring()
        #expect(await until { engine.heard.count == 2 })
        #expect(engine.now == ["crashes": "on", "usage": "off"])
    }

    @Test func manyClicksEndWithTheLast() async {
        let (chosen, engine) = (Chosen(), Engine(isSlow: true))
        let switches = switches(chosen, engine)
        for isOn in [false, true, false, true, false] {
            chosen.usage = isOn
            switches.bring()
        }
        #expect(await until { engine.heard.count >= 2 })
        // One more while that is said.
        chosen.crashes = false
        switches.bring()
        #expect(await until { engine.now == ["crashes": "off", "usage": "off"] })
        await aMoment()
        #expect(engine.now == ["crashes": "off", "usage": "off"])
    }

    @Test func whatFailsIsShownAndSaidAgain() async {
        let (chosen, engine) = (Chosen(), Engine(failing: 1))
        chosen.crashes = false
        let switches = switches(chosen, engine, pause: .milliseconds(200))
        switches.bring()
        // The other is said all the same.
        #expect(await until { switches.trouble == "No room on the disk." })
        #expect(engine.heard == ["telemetry usage on"])
        #expect(await until { switches.trouble == nil })
        #expect(engine.now == ["crashes": "off", "usage": "on"])
    }

    @Test func withoutAnEngineThereIsNothingToSay() async {
        let asked = Mutex(0)
        let switches = EngineSwitches(pause: .milliseconds(10), wanted: { (false, false) }, run: { _ in
            asked.withLock { $0 += 1 }
            throw PacerProgramError.missing
        })
        switches.bring()
        await aMoment()
        #expect(switches.trouble == nil)
        #expect(asked.withLock { $0 } == 1)
    }
}
