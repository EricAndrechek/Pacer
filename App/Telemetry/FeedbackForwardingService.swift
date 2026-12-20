import Foundation
import PacerCore

/// Passes on to Pacer's makers what somebody said with `pacer feedback`: the text, cleaned by
/// `TelemetryScrubber`, and the kind of the last verdict. It goes to Sentry as user feedback, as
/// 0.9's command line sent it, under "Crash reports and performance" and the same five a day.
///
/// What was said while that was off is never sent.
enum FeedbackForwardingService {
    private static let placeKey = "pacer.telemetry.feedback.place"
    private static let between: Duration = .seconds(3_600)
    /// The launch comes first.
    private static let launchDelay: Duration = .seconds(15)

    /// For as long as the app runs. A look is the length of one file, unless something was said.
    static func start() {
        guard LaunchMode.isNormalLaunch else { return }
        Task.detached(priority: .utility) {
            try? await Task.sleep(for: launchDelay)
            while !Task.isCancelled {
                await passOn(FeedbackNotes())
                try? await Task.sleep(for: between, tolerance: .seconds(600))
            }
        }
    }

    private static func passOn(_ file: FeedbackNotes) async {
        let store = PacerPreferences.privateStore
        func keep(_ place: UInt64) {
            if place != UInt64(store.integer(forKey: placeKey)) { store.set(Int(place), forKey: placeKey) }
        }
        let isOff = ProcessInfo.processInfo.environment["PACER_TELEMETRY"] == "off"
        guard !isOff, TelemetryController.crashAllowed,
              let dsn = TelemetryController.dsn.flatMap(SentryEnvelope.DSN.init) else { return keep(file.length) }
        guard let (notes, end) = try? file.after(UInt64(max(0, store.integer(forKey: placeKey)))) else { return }
        for note in notes {
            let folder = URL(filePath: TelemetryController.cacheDirectory)
            let message = SentryEnvelope.feedback(
                message: note.text, release: TelemetryController.release,
                environment: TelemetryController.environment,
                tags: note.verdict.map { ["last_verdict": $0] } ?? [:],
                installId: AnalyticsIdentity.installId(in: folder))
            if let message {
                // The rest waits for the next day, or until there is a network.
                guard TelemetryBudget.shared.take(.feedback) else { return }
                let request = SentryEnvelope.request(message, dsn: dsn, timeout: 10)
                let answer = try? await URLSession.shared.data(for: request).1
                let status = (answer as? HTTPURLResponse)?.statusCode
                // One that the server does not want today it will not want tomorrow.
                guard let status, status < 500, status != 429 else {
                    TelemetryBudget.shared.refund(.feedback)
                    Log.write("Telemetry", "pacer feedback waits: HTTP \(status.map(String.init) ?? "none")")
                    return
                }
                Log.write("Telemetry", "pacer feedback passed on: HTTP \(status)")
            }
            keep(note.end)
        }
        keep(end)
    }
}
