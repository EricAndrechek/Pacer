import Testing
@testable import PacerCore

@Suite("Hang report policy", .serialized)
struct HangReportPolicyTests {
    @Test("awake: sent; asleep: not sent")
    func decision() {
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .dashboard, screenLocked: false) == .send)
        #expect(HangReportPolicy.decide(displaysAsleep: true, visible: .dashboard, screenLocked: false)
                == .displaysAsleep)
    }

    @Test("a held-back hang is counted, a sent one is not")
    func counting() {
        _ = TelemetryCounters.drain()
        #expect(HangReportPolicy.admit(.send))
        #expect(TelemetryCounters.drain()[HangReportPolicy.asleepCounter] == nil)
        #expect(!HangReportPolicy.admit(.displaysAsleep))
        #expect(!HangReportPolicy.admit(.displaysAsleep))
        #expect(TelemetryCounters.drain()[HangReportPolicy.asleepCounter] == 2)
    }

    // MARK: Locked and unseen (#616)

    @Test("locked with nothing of Pacer on screen: counted, not sent")
    func unseenLocked() {
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .nothing, screenLocked: true)
                == .unseenLocked)
        _ = TelemetryCounters.drain()
        #expect(!HangReportPolicy.admit(.unseenLocked))
        let counts = TelemetryCounters.drain()
        #expect(counts[HangReportPolicy.unseenLockedCounter] == 1)
        #expect(counts[HangReportPolicy.asleepCounter] == nil)
        // A health counter: it goes to Sentry with the daily check-in.
        #expect(!CounterRouting.isUsage(HangReportPolicy.unseenLockedCounter))
    }

    @Test("anything of Pacer visible: sent")
    func visibleIsSent() {
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .dashboard, screenLocked: false) == .send)
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .menubar, screenLocked: false) == .send)
        // Unseen but unlocked (covered by other apps, a screen saver without
        // a lock): someone is at the Mac, and it is sent as before.
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .nothing, screenLocked: false) == .send)
        _ = TelemetryCounters.drain()
        #expect(HangReportPolicy.admit(.send))
        let counts = TelemetryCounters.drain()
        #expect(counts[HangReportPolicy.unseenLockedCounter] == nil)
        #expect(counts[HangReportPolicy.asleepCounter] == nil)
    }

    @Test("unclear: sent")
    func unclearIsSent() {
        // The window server did not answer in time.
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: .nothing, screenLocked: nil) == .send)
        // A hang at launch, before the app reported what is on screen.
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: nil, screenLocked: nil) == .send)
        #expect(HangReportPolicy.decide(displaysAsleep: false, visible: nil, screenLocked: true) == .send)
    }

    @Test("asleep and locked counts once, as asleep")
    func asleepFirst() {
        #expect(HangReportPolicy.decide(displaysAsleep: true, visible: .nothing, screenLocked: true)
                == .displaysAsleep)
    }

    /// The reporter decides from the hang's first reading, as its tally holds
    /// it: the same readings the event's `hang.visible` tag is built from.
    @Test("from the hang's readings")
    func fromTally() {
        let napped = SchedulingSnapshot(napped: true, role: "background", runState: .runnable,
                                        basePriority: 4, maxPriority: 4, qos: "user-interactive")
        let away = AppPresence(policy: "accessory", dashboard: .closed, appVisible: false)
        let front = AppPresence(policy: "regular", active: true, dashboard: .visible, appVisible: true)

        // 2026-12-11's four: screen locked 1/1, visible none 1/1.
        var locked = HangSchedulingTally()
        locked.add(napped, presence: away, screenLocked: true)
        #expect(HangReportPolicy.decide(displaysAsleep: false, tally: locked) == .unseenLocked)

        // The lock read did not answer: unclear, sent.
        var unknown = HangSchedulingTally()
        unknown.add(napped, presence: away, screenLocked: nil)
        #expect(HangReportPolicy.decide(displaysAsleep: false, tally: unknown) == .send)

        // In front of someone.
        var seen = HangSchedulingTally()
        seen.add(SchedulingSnapshot(napped: false), presence: front, screenLocked: false)
        #expect(HangReportPolicy.decide(displaysAsleep: false, tally: seen) == .send)

        // Locked at one reading, unlocked at the next: someone came back.
        var back = HangSchedulingTally()
        back.add(napped, presence: away, screenLocked: true)
        back.add(SchedulingSnapshot(napped: false), presence: front, screenLocked: false)
        #expect(HangReportPolicy.decide(displaysAsleep: false, tally: back) == .send)

        // No reading at all.
        #expect(HangReportPolicy.decide(displaysAsleep: false, tally: HangSchedulingTally()) == .send)
    }

    @Test("state defaults to awake and round-trips")
    func state() {
        DisplaySleepState.set(asleep: true)
        #expect(DisplaySleepState.isAsleep)
        DisplaySleepState.set(asleep: false)
        #expect(!DisplaySleepState.isAsleep)
    }
}

@Suite("Hang Mac state")
struct HangMacStateTests {
    private let load = MachineLoad(loadPerCore: 3, compressorBytes: 0, swapUsedBytes: 0, physicalBytes: 16 << 30)

    @Test("tags are strings prefixed mac., plus displays and verdict")
    func tags() {
        let tags = HangMacState.tags(load: load, pressure: .warning, displaysAsleep: false, verdict: .starved,
                                     thermal: .nominal, lowPower: false)
        #expect(tags["mac.load_per_core"] == "2_4")
        #expect(tags["mac.pressure"] == "warning")
        #expect(tags["mac.low_power"] == "false")
        #expect(tags["mac.ram_gb"] != nil)
        #expect(tags["hang.displays"] == "awake")
        #expect(tags["hang.verdict"] == "starved")
    }

    @Test("no verdict, no tag; asleep displays")
    func noVerdict() {
        let tags = HangMacState.tags(load: load, pressure: .normal, displaysAsleep: true, thermal: .nominal, lowPower: false)
        #expect(tags["hang.verdict"] == nil)
        #expect(tags["hang.displays"] == "asleep")
    }

    @Test("log suffix")
    func suffix() {
        #expect(HangMacState.logSuffix(load: load, pressure: .warning, displaysAsleep: false, verdict: .starved)
                == " · load 2_4 · pressure warning · verdict starved · displays awake")
    }
}
