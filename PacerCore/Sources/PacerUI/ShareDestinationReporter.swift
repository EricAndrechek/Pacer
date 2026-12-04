import AppKit
import PacerCore

/// Reports where the system share picker sent the image, as
/// `chart_image_shared`: the service as an allow-listed token
/// (`AnalyticsEvent.ShareService`, anything unlisted is `other`), the outcome,
/// and the chart. Nothing about the image or the recipient is read.
///
/// `NSSharingServicePicker.delegate` and `NSSharingService.delegate` are both
/// weak, and the popover that started the share can close long before a
/// service finishes (Mail, AirDrop's panel). So a reporter keeps itself alive
/// in `inFlight` from the moment it is begun until it reports, and a timeout
/// ends one that never hears back, so the set cannot grow without bound.
@MainActor
public final class ShareDestinationReporter: NSObject, @preconcurrency NSSharingServicePickerDelegate, NSSharingServiceDelegate {
    private static var inFlight: [ObjectIdentifier: ShareDestinationReporter] = [:]

    /// Reporters still waiting for their service to answer.
    public static var inFlightCount: Int { inFlight.count }

    /// How long a service gets to answer before the share counts as cancelled.
    public static let defaultTimeout: Duration = .seconds(600)

    private let chart: AnalyticsEvent.ShareChart
    private let emit: (AnalyticsEvent) -> Void
    private var service = AnalyticsEvent.ShareService.other
    private var reported = false
    private var picker: NSSharingServicePicker?
    private var timeoutTask: Task<Void, Never>?

    /// Creates a reporter and keeps it alive until it reports.
    public static func begin(
        chart: AnalyticsEvent.ShareChart,
        timeout: Duration = defaultTimeout,
        emit: @escaping (AnalyticsEvent) -> Void = { Analytics.capture($0) }
    ) -> ShareDestinationReporter {
        let reporter = ShareDestinationReporter(chart: chart, emit: emit)
        inFlight[ObjectIdentifier(reporter)] = reporter
        reporter.timeoutTask = Task { @MainActor [weak reporter] in
            do { try await Task.sleep(for: timeout) } catch { return }
            reporter?.report(.cancelled)
        }
        return reporter
    }

    private init(chart: AnalyticsEvent.ShareChart, emit: @escaping (AnalyticsEvent) -> Void) {
        self.chart = chart
        self.emit = emit
    }

    /// Shows the system picker, which this reporter then owns.
    public func present(_ items: [Any], relativeTo view: NSView) {
        guard !items.isEmpty else { report(.cancelled); return }
        let picker = NSSharingServicePicker(items: items)
        picker.delegate = self
        self.picker = picker
        picker.show(relativeTo: view.bounds, of: view, preferredEdge: .minY)
    }

    public func report(_ outcome: AnalyticsEvent.ShareOutcome) {
        // A service can answer both didShare and a later failure callback.
        guard !reported else { return }
        reported = true
        timeoutTask?.cancel()
        timeoutTask = nil
        picker = nil
        Self.inFlight[ObjectIdentifier(self)] = nil
        emit(.chartImageShared(service: service, outcome: outcome, chart: chart))
    }

    public func sharingServicePicker(_ picker: NSSharingServicePicker, didChoose service: NSSharingService?) {
        guard let service else { report(.cancelled); return }
        self.service = AnalyticsEvent.ShareService(title: service.title)
    }

    public func sharingServicePicker(
        _ picker: NSSharingServicePicker, delegateFor sharingService: NSSharingService
    ) -> NSSharingServiceDelegate? { self }

    public func sharingService(_ sharingService: NSSharingService, didShareItems items: [Any]) {
        report(.shared)
    }

    public func sharingService(_ sharingService: NSSharingService, didFailToShareItems items: [Any], error: Error) {
        // Closing a service's own window is a cancel, not a failure.
        let cancelled = (error as NSError).domain == NSCocoaErrorDomain
            && (error as NSError).code == NSUserCancelledError
        report(cancelled ? .cancelled : .failed)
    }
}
