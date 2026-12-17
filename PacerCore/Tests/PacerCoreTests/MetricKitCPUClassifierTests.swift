import Foundation
import Testing
@testable import PacerCore

@Suite("MetricKit CPU classifier")
struct MetricKitCPUClassifierTests {
    typealias Classifier = MetricKitCPUClassifier

    static let grader = "MXCPUException totalCPUTime:90 sec totalSampledTime:120 sec"
    static let busy = "MXCPUException totalCPUTime:300 sec totalSampledTime:100 sec"
    static let mx = "mx_cpu_exception"

    /// When the reports below begin. They cover the 100 or 120 s from here.
    static let start = Date(timeIntervalSince1970: 1_800_000_000)

    /// The governor's changes, in seconds from `start`.
    static func arena(_ changes: (String, Double)...) -> ArenaBusyModes {
        var modes = ArenaBusyModes()
        for (mode, at) in changes { _ = modes.note(mode, at: start.addingTimeInterval(at)) }
        return modes
    }

    static func decide(_ modes: ArenaBusyModes, value: String? = grader, mechanism: String? = mx,
                       timestamp: Date? = start, stamp: Classifier.Stamp = .start, cores: Int = 10) -> Classifier.Decision {
        Classifier.decide(mechanism: mechanism, exceptionValue: value, timestamp: timestamp, stamp: stamp,
                          modes: modes, cores: cores)
    }

    @Test("one core of CPU while the grader runs full is demoted and grouped")
    func demoted() {
        #expect(Self.decide(Self.arena(("full", -600))) == .demoteAsArena)
        #expect(Self.decide(Self.arena(("multi", -600)), value: Self.busy) == .demoteAsArena)
        #expect(Classifier.fingerprint == ["metrickit-cpu", "arena"])
    }

    /// PACER-4K (#670): the report's window, its arrival and the governor's
    /// changes as they were logged. The mode was `fifth` again a second before
    /// the report came.
    @Test("a grader that ran full and is back at a fifth when the report arrives is still the grader")
    func modeChangedBeforeDelivery() {
        let modes = Self.arena(("fifth", -1254), ("full", 36.2), ("fifth", 124.3))
        #expect(Self.decide(modes, value: "MXCPUException totalCPUTime:90 sec totalSampledTime:119.922 sec")
                == .demoteAsArena)
        // Under a speed-up, then a full core, then the share: each counts for
        // as long as it lasted.
        let spedUp = Self.arena(("multi", -60), ("full", 30), ("fifth", 60))
        #expect(Self.decide(spedUp, value: Self.busy) == .demoteAsArena)
    }

    @Test("a grader that never left the cheap modes is not the cause")
    func cheapModes() {
        #expect(Self.decide(ArenaBusyModes()) == .unchanged)
        #expect(Self.decide(Self.arena(("fifth", -600))) == .unchanged)
        #expect(Self.decide(Self.arena(("paused", -600), ("fifth", 30), ("paused", 60))) == .unchanged)
    }

    @Test("a busy spell outside the report's own minutes does not excuse it")
    func busyAtAnotherTime() {
        // It ended a minute before.
        #expect(Self.decide(Self.arena(("full", -3600), ("fifth", -60))) == .unchanged)
        // It began after, and is on now, as the report is sent.
        #expect(Self.decide(Self.arena(("fifth", -600), ("full", 121))) == .unchanged)
    }

    /// Someone comes back to the Mac, and the arena leaves `full` two seconds
    /// later. CPU burned from then on is not the arena's.
    @Test("a moment of a busy mode does not excuse a whole report")
    func aMomentOfBusy() {
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", 2))) == .unchanged)
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", 2)), stamp: .delivery) == .demoteAsArena)
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", -178)), stamp: .delivery) == .unchanged)
        // Stamped at delivery: the minutes ended 5 s before, so began at -125.
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", -123)), stamp: .delivery) == .unchanged)
        #expect(Self.decide(Self.arena(("multi", -600), ("fifth", 1)), value: Self.busy) == .unchanged)
        // Two spells add up: 80 s of a core and 40 s of a fifth can be 90 s.
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", 40), ("full", 80), ("fifth", 200))) == .demoteAsArena)
    }

    @Test("more CPU than the mode allows is not the grader")
    func tooMuchCPU() {
        #expect(Self.decide(Self.arena(("full", -600)), value: Self.busy) == .unchanged)
        #expect(Self.decide(Self.arena(("full", -600), ("fifth", 90)), value: Self.busy) == .unchanged)
        #expect(Self.decide(Self.arena(("multi", -600)), value: Self.busy, cores: 2) == .unchanged)
    }

    /// Before macOS 27 the timestamp is the delivery, rounded down to the
    /// minute, so the report's minutes are the ones before it.
    @Test("a report stamped when it was delivered is judged by the minutes before")
    func stampedAtDelivery() {
        let ended = Self.arena(("full", -150), ("fifth", -30))
        #expect(Self.decide(ended, stamp: .delivery) == .demoteAsArena)
        #expect(Self.decide(ended, stamp: .start) == .unchanged)
        #expect(Self.decide(Self.arena(("full", -3600), ("fifth", -600)), stamp: .delivery) == .unchanged)
    }

    @Test("a report that does not say how much CPU, or when, stays as it is")
    func unparsable() {
        let full = Self.arena(("full", -600))
        #expect(Self.decide(full, value: "something else") == .unchanged)
        #expect(Self.decide(full, value: nil) == .unchanged)
        #expect(Self.decide(full, timestamp: nil) == .unchanged)
    }

    @Test("only CPU exceptions are touched")
    func otherMechanisms() {
        let full = Self.arena(("full", -600))
        #expect(Self.decide(full, mechanism: "mx_hang_diagnostic") == .unchanged)
        #expect(Self.decide(full, mechanism: nil) == .unchanged)
    }

    @Test("the CPU and sampled seconds are read from the SDK's exception value")
    func average() throws {
        let value = "MXCPUException totalCPUTime:90 sec totalSampledTime:144.765 sec"
        let seconds = try #require(Classifier.seconds(exceptionValue: value))
        #expect(seconds == (90, 144.765))
    }

    // MARK: The record (`ArenaBusyModes`, `ArenaBusyModeLog`)

    /// MetricKit can deliver after a relaunch, and the new process has seen
    /// none of the modes its report is about.
    @Test("the record survives a relaunch")
    func relaunch() {
        withTestDefaults(prefix: "arena-busy-modes") { store in
            let before = ArenaBusyModeLog(store: store, started: Self.start.addingTimeInterval(-900))
            before.note("full", at: Self.start.addingTimeInterval(-600))
            before.note("fifth", at: Self.start.addingTimeInterval(110))

            let after = ArenaBusyModeLog(store: store, started: Self.start.addingTimeInterval(300))
            #expect(Self.decide(after.modes) == .demoteAsArena)
            after.note("fifth", at: Self.start.addingTimeInterval(310))
            #expect(Self.decide(after.modes) == .demoteAsArena)
        }
    }

    /// Pacer ended in `full`: that says nothing about the next run, whose
    /// arena may not have started yet.
    @Test("a busy mode left open when Pacer ended stops at the next launch")
    func openAcrossARelaunch() {
        withTestDefaults(prefix: "arena-busy-modes") { store in
            ArenaBusyModeLog(store: store, started: Self.start.addingTimeInterval(-900))
                .note("full", at: Self.start.addingTimeInterval(-600))

            let after = ArenaBusyModeLog(store: store, started: Self.start.addingTimeInterval(200))
            #expect(Self.decide(after.modes) == .demoteAsArena)
            #expect(Self.decide(after.modes, timestamp: Self.start.addingTimeInterval(201)) == .unchanged)
        }
    }

    @Test("only a busy mode starting or ending changes the record, so only that is written")
    func writes() {
        var modes = ArenaBusyModes()
        let at = Self.start
        let changes: [(String, Double)] = [("fifth", 0), ("paused", 0), ("full", 0), ("full", 30), ("multi", 60),
                                           ("fifth", 90), ("paused", 120)]
        let written = changes.map { modes.note($0.0, at: at.addingTimeInterval($0.1)) }
        #expect(written == [false, false, true, false, true, true, false])
        #expect(modes.spans.map(\.mode) == ["full", "multi"])
        #expect(modes.spans.map { $0.to?.timeIntervalSince(at) } == [60, 90])
    }

    @Test("the record keeps a day, and never grows past its cap")
    func bounded() {
        var modes = Self.arena(("full", 0), ("fifth", 60), ("full", 3600), ("fifth", 3660))
        _ = modes.note("full", at: Self.start.addingTimeInterval(86_400 + 1800))
        #expect(modes.spans.map { $0.from.timeIntervalSince(Self.start) } == [3600.0, 86_400.0 + 1800.0])
        for i in 0..<1_000 {
            _ = modes.note(i.isMultiple(of: 2) ? "multi" : "full", at: Self.start.addingTimeInterval(90_000 + Double(i)))
        }
        #expect(modes.spans.count == ArenaBusyModes.most)
        #expect(modes.spans.last?.to == nil)
    }
}
