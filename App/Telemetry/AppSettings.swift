import Foundation
import PacerClient
import PacerCore
import PacerFeed

extension AppSettingsFollower {
    /// The app's. A diagnostic run reads beside the person's Pacer and writes nothing: no copy, and
    /// nothing carried to an engine.
    static let shared = AppSettingsFollower(
        feed: .shared, label: .shared,
        stores: .init(mine: PacerPreferences.privateStore, shared: PacerPreferences.store),
        mayWrite: LaunchMode.isNormalLaunch,
        // The README's pictures choose what the label shows, and an engine's look must not land
        // over that.
        drawsLook: !LaunchMode.current.contains(.screenshot),
        // An "off" while the engine does not answer, as at a terminal, stopped after 30 s. Only in
        // the Pacer that somebody uses: a diagnostic run is beside it.
        program: { words in
            guard LaunchMode.isNormalLaunch else { return false }
            return await AppSettingsFollower.running(MacSetup.program)(words)
        },
        switchesChanged: { crashesTurnedOn in
            // What macOS kept of crashes while they were off is not told now.
            if crashesTurnedOn { CrashReportForwardingService.beginAnew() }
            TelemetryController.shared.togglesWritten()
            AnalyticsController.shared.toggleWritten()
        },
        lookChanged: { AnalyticsUsage.shared.menuBarMayHaveChanged() })
}
