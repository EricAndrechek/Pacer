import Foundation
import Testing
@testable import PacerCore

/// `SampleWriteSignal.generation` is what the menu-bar label keys its reads of
/// today's totals and the newest turn on (PACER-19). It must move on every
/// cycle that wrote samples, and on nothing else, or the label either misses
/// a turn or reads the store for nothing.
@Suite("Sample write signal")
@MainActor
struct SampleWriteSignalTests {

    private static func post(_ center: NotificationCenter, _ summary: ScanCycleSummary?) {
        center.post(name: .pacerScanCycleDidComplete, object: summary)
    }

    @Test func aCycleThatWroteSamplesMovesIt() {
        let center = NotificationCenter()
        let signal = SampleWriteSignal(center: center)
        #expect(signal.generation == 0)

        Self.post(center, ScanCycleSummary(samplesChanged: true))
        #expect(signal.generation == 1)
        // Every one counts, however close together: two cycles in the same
        // second are two writes.
        Self.post(center, ScanCycleSummary(samplesChanged: true, projectAttributionChanged: true))
        #expect(signal.generation == 2)
    }

    @Test func aPollOrARebucketingAloneLeavesIt() {
        let center = NotificationCenter()
        let signal = SampleWriteSignal(center: center)

        // A poll writes rate-limit rows; the label reloads those on
        // `RateLimitWriteSignal`, not on this.
        Self.post(center, ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgA"))
        // An alias edit moves turns between projects, not between days,
        // models or accounts.
        Self.post(center, ScanCycleSummary(projectAttributionChanged: true))
        #expect(signal.generation == 0)
    }

    /// A post that does not say what changed can only cause a read.
    @Test func aPostWithoutASummaryCounts() {
        let center = NotificationCenter()
        let signal = SampleWriteSignal(center: center)
        Self.post(center, nil)
        #expect(signal.generation == 1)
    }
}

/// `SampleWriteSignal.dashboardGeneration` is what the dashboard's rollup
/// cards key their reads on in place of `@Query` (#428). It must follow the
/// gate: every samples cycle while any display is awake, none while every
/// display sleeps, and exactly one on wake when a held cycle wrote samples,
/// so a card is never left stale and never reads for nobody.
@Suite("Sample write signal, dashboard copy")
@MainActor
struct SampleWriteSignalDashboardTests {

    /// A gate and a signal on their own center, with displays the test drives.
    @MainActor
    private final class Rig {
        let center = NotificationCenter()
        var allAsleep = false
        private(set) var gate: ViewRefreshGate!
        private(set) var signal: SampleWriteSignal!

        init() {
            gate = ViewRefreshGate(center: center,
                                   allDisplaysAsleep: { [unowned self] in self.allAsleep },
                                   log: { _ in })
            signal = SampleWriteSignal(center: center)
        }

        func post(_ summary: ScanCycleSummary?) {
            center.post(name: .pacerScanCycleDidComplete, object: summary)
        }

        func sleep() {
            allAsleep = true
            gate.displaysReported(asleep: true)
        }

        func wake() {
            allAsleep = false
            gate.displaysReported(asleep: false)
        }
    }

    @Test func awakeItMovesWithEverySamplesCycle() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: false)
        rig.post(ScanCycleSummary(samplesChanged: true))
        rig.post(ScanCycleSummary(samplesChanged: true))
        #expect(rig.signal.generation == 2)
        #expect(rig.signal.dashboardGeneration == 2)
    }

    @Test func aPollOrARebucketingLeavesItLikeTheRawOne() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: false)
        rig.post(ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgA"))
        rig.post(ScanCycleSummary(projectAttributionChanged: true))
        #expect(rig.signal.dashboardGeneration == 0)
        // No summary: counts, as the raw one does.
        rig.post(nil)
        #expect(rig.signal.dashboardGeneration == 1)
    }

    @Test func asleepItHoldsAndWakeMovesItOnce() {
        let rig = Rig()
        rig.sleep()
        for _ in 0..<5 { rig.post(ScanCycleSummary(samplesChanged: true)) }
        rig.post(ScanCycleSummary(rateLimitsChanged: true))
        // The raw one keeps counting: the menu bar and alerts never wait.
        #expect(rig.signal.generation == 5)
        #expect(rig.signal.dashboardGeneration == 0)

        rig.wake()
        #expect(rig.signal.dashboardGeneration == 1)
        // A second wake report delivers nothing new.
        rig.gate.displaysReported(asleep: false)
        #expect(rig.signal.dashboardGeneration == 1)
    }

    /// A night of polls and nothing else changed no rollup: the wake must not
    /// send every card to the store for nothing.
    @Test func aWakeAfterOnlyPollsLeavesIt() {
        let rig = Rig()
        rig.sleep()
        rig.post(ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgA"))
        rig.post(ScanCycleSummary(rateLimitsChanged: true, rateLimitAccountId: "orgB"))
        rig.wake()
        #expect(rig.signal.dashboardGeneration == 0)
    }

    @Test func nothingMovesItOnceQuitHasBegun() {
        let rig = Rig()
        rig.gate.displaysReported(asleep: false)
        rig.gate.beginTermination()
        rig.post(ScanCycleSummary(samplesChanged: true))
        #expect(rig.signal.generation == 1)
        #expect(rig.signal.dashboardGeneration == 0)
    }
}

/// A project merge writes no samples, so `dashboardGeneration` stays put; a
/// collection-scoped History read must still reload (#200).
@Suite("Sample write signal, attribution copy")
@MainActor
struct SampleWriteSignalAttributionTests {

    @Test func aMergeWithNoSamplesMovesOnlyTheAttributionGeneration() {
        let center = NotificationCenter()
        let gate = ViewRefreshGate(center: center, allDisplaysAsleep: { false }, log: { _ in })
        let signal = SampleWriteSignal(center: center)
        _ = gate
        center.post(name: .pacerScanCycleDidComplete,
                    object: ScanCycleSummary(projectAttributionChanged: true))
        #expect(signal.dashboardGeneration == 0)
        #expect(signal.attributionDashboardGeneration == 1)
        // Samples alone leave it.
        center.post(name: .pacerScanCycleDidComplete, object: ScanCycleSummary(samplesChanged: true))
        #expect(signal.dashboardGeneration == 1)
        #expect(signal.attributionDashboardGeneration == 1)
    }
}
