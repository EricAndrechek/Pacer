import Foundation
import Testing
@testable import PacerCore
import PacerUI
import AppKit

@Suite("Chart share telemetry")
struct ChartShareTelemetryTests {

    @Test("known service titles map to their token, anything else to other")
    func serviceMapping() {
        typealias S = AnalyticsEvent.ShareService
        #expect(S(title: "Messages") == .messages)
        #expect(S(title: " AirDrop ") == .airdrop)
        #expect(S(title: "Add to Notes") == .notes)
        #expect(S(title: "Copy Link") == .copyLink)
        #expect(S(title: "X") == .x)
        #expect(S(title: "Slack") == .slack)
        #expect(S(title: "Bob's Secret App") == .other)
        #expect(S(title: "Nachrichten") == .other)
        #expect(S(title: nil) == .other)
        #expect(S(title: "") == .other)
    }

    @Test("once a day per chart")
    func dailyDedup() throws {
        let testDefaults = TestDefaults(prefix: "share-gate")
        let store = testDefaults.defaults
        var cal = Calendar(identifier: .gregorian)
        cal.timeZone = TimeZone(identifier: "UTC")!
        let morning = Date(timeIntervalSince1970: 1_800_000_000)
        let evening = morning.addingTimeInterval(3_600)
        let tomorrow = morning.addingTimeInterval(86_400)
        func take(_ c: AnalyticsEvent.ShareChart, _ d: Date) -> Bool {
            ChartShareShownGate.take(c, now: d, calendar: cal, store: store)
        }
        #expect(take(.fiveHour, morning))
        #expect(!take(.fiveHour, evening))
        #expect(take(.sevenDay, evening))
        #expect(take(.fiveHour, tomorrow))
        #expect(!take(.fiveHour, tomorrow))
    }

    @Test("payloads hold only allow-listed values")
    func payloads() {
        let charts = Set(AnalyticsEvent.ShareChart.allCases.map(\.rawValue))
        let services = Set(AnalyticsEvent.ShareService.allCases.map(\.rawValue))
        let outcomes = Set(AnalyticsEvent.ShareOutcome.allCases.map(\.rawValue))
        for chart in AnalyticsEvent.ShareChart.allCases {
            let shown = AnalyticsEvent.chartShareShown(chart: chart)
            #expect(shown.name == "chart_share_shown")
            #expect(Set(shown.properties.keys) == ["chart"])
            for service in AnalyticsEvent.ShareService.allCases {
                for outcome in AnalyticsEvent.ShareOutcome.allCases {
                    let e = AnalyticsEvent.chartImageShared(service: service, outcome: outcome, chart: chart)
                    #expect(e.name == "chart_image_shared")
                    #expect(Set(e.properties.keys) == ["service", "outcome", "chart"])
                    guard case .string(let s)? = e.properties["service"],
                          case .string(let o)? = e.properties["outcome"],
                          case .string(let c)? = e.properties["chart"] else {
                        Issue.record("non-string property"); continue
                    }
                    #expect(services.contains(s) && outcomes.contains(o) && charts.contains(c))
                }
            }
        }
    }
}

@MainActor
// Serialized: both tests read the process-wide in-flight set, so running them
// in parallel lets one test's reporter skew the other's count.
@Suite("Share destination reporter lifetime", .serialized)
struct ShareDestinationReporterTests {

    final class Captured { var events: [AnalyticsEvent] = [] }

    @Test("reports once and leaves the in-flight set, with nothing else holding it")
    func survivesAndReportsOnce() {
        let before = ShareDestinationReporter.inFlightCount
        let got = Captured()
        // No local reference survives this scope: only the in-flight set holds it.
        weak var weakReporter: ShareDestinationReporter?
        do {
            let r = ShareDestinationReporter.begin(chart: .fiveHour) { got.events.append($0) }
            weakReporter = r
        }
        #expect(weakReporter != nil)
        #expect(ShareDestinationReporter.inFlightCount == before + 1)
        let r = weakReporter!
        r.report(.shared)
        r.report(.failed)
        #expect(got.events.count == 1)
        #expect(ShareDestinationReporter.inFlightCount == before)
    }

    @Test("a service that never answers is reported as cancelled after the timeout")
    func timesOut() async throws {
        let before = ShareDestinationReporter.inFlightCount
        let got = Captured()
        _ = ShareDestinationReporter.begin(chart: .sevenDay, timeout: .milliseconds(20)) { got.events.append($0) }
        // Wait for the timeout to fire, up to a generous deadline: a loaded CI
        // runner can hold the main actor far longer than the 20 ms timeout.
        let deadline = ContinuousClock.now + .seconds(20)
        while got.events.isEmpty, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(25))
        }
        #expect(got.events.count == 1)
        #expect(ShareDestinationReporter.inFlightCount == before)
    }
}
