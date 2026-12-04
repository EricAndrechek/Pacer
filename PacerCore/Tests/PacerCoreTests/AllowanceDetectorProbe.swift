import Foundation
import SwiftData
import Testing
@testable import PacerCore

/// The allowance detector (#227) on a COPY of a real store. Opt-in:
///
///     mkdir -p /tmp/allowanceprobe && cp -c ~/Library/Group\ Containers/…/pacer.sqlite* /tmp/allowanceprobe/
///     PACER_ALLOWANCE_PROBE=/tmp/allowanceprobe/pacer.sqlite swift test --package-path PacerCore --filter AllowanceDetectorProbe
///
/// Measures the last `PACER_ALLOWANCE_PROBE_DAYS` days (default 7, at most
/// the catch-up limit) from a fresh state, sends nothing, and prints every
/// `[Allowance]` line, the events it would have sent and how long the run
/// took. The detector never writes the store; the copy is only so a probe
/// never holds the live one open.
@Suite("Allowance detector probe", .enabled(if: ProcessInfo.processInfo.environment["PACER_ALLOWANCE_PROBE"] != nil))
struct AllowanceDetectorProbe {

    @Test func measuresTheRealStore() async throws {
        let env = ProcessInfo.processInfo.environment
        let url = URL(fileURLWithPath: env["PACER_ALLOWANCE_PROBE"]!)
        let live = (try? PacerStore.storeURL())?.standardizedFileURL.path
        try #require(url.standardizedFileURL.path != live && !url.path.contains("/Group Containers/"),
                     "point PACER_ALLOWANCE_PROBE at a copy, not the live store")
        let container = try ModelContainer(for: Schema(PacerStore.allModelTypes),
                                           configurations: ModelConfiguration(url: url))
        let days = min(Int(env["PACER_ALLOWANCE_PROBE_DAYS"] ?? "") ?? 7, AllowanceDetector.maxCatchUpDays)

        let suite = "pacer.test.allowance-probe.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let stateStore = AllowanceStateStore(defaults: defaults)
        var state = AllowanceDetector.State()
        let start = Calendar.current.date(byAdding: .day, value: -(days + 1),
                                          to: Calendar.current.startOfDay(for: Date()))!
        state.lastDay = TokenSample.formatDate(start)
        stateStore.save(state)

        let worker = await Task.detached { AllowanceDetectorWorker(modelContainer: container) }.value
        let report = try #require(try await worker.runIfDue(
            stateStore: stateStore, usageAllowed: { false }, emit: { _ in }))
        for o in report.outcomes { for line in o.lines { print("[Allowance] \(line)") } }
        var tally: [String: Int] = [:]
        for e in report.events { tally[e.name, default: 0] += 1 }
        print("=== \(report.days.first ?? "")…\(report.days.last ?? ""): \(report.outcomes.count) account-days, "
              + "\(report.events.count) events \(tally.sorted { $0.key < $1.key }), "
              + String(format: "%.0f ms", report.elapsed * 1000))
        #expect(report.days.count == days)
        #expect(report.sent == 0)
    }
}
