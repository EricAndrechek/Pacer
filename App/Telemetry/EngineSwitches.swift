import Foundation
import PacerClient
import PacerCore
import PacerFeed

extension EngineSwitches {
    /// Of the engine in this app. Only in the Pacer that somebody uses: a diagnostic run is beside
    /// it, and would tell its engine something else.
    static let shared = EngineSwitches(
        wanted: {
            // Started with PACER_TELEMETRY=off, the app sends nothing, and so nor does its engine.
            guard ProcessInfo.processInfo.environment["PACER_TELEMETRY"] != "off" else { return (false, false) }
            let wanted = TelemetryConsent.current(store: PacerPreferences.store)
            return (wanted.crashes, wanted.usage)
        },
        run: { words in
            guard LaunchMode.isNormalLaunch else { throw PacerProgramError.missing }
            return try await MacSetup.program.run(words)
        })
}
