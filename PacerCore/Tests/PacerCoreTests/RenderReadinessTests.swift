import Testing
import Foundation
@testable import PacerCore

/// Nonisolated on purpose: the tracker has no actor, so nothing here depends on
/// the main actor's schedule (parallel @MainActor suites starved it in CI).
struct RenderReadinessTests {
    @Test func idleWhenNothingPending() async {
        let t = RenderReadinessTracker(isEnabled: true)
        #expect(await t.waitUntilIdle(timeout: .seconds(30), quiet: .milliseconds(20)) == .idle)
    }

    @Test func waitsForPendingLoadThenReturnsIdle() async {
        let t = RenderReadinessTracker(isEnabled: true)
        let ended = Mutex2(false)
        let token = t.begin("history.projects")
        Task.detached {
            try? await Task.sleep(for: .milliseconds(150))
            ended.set(true)
            t.end(token)
        }
        #expect(await t.waitUntilIdle(timeout: .seconds(60), quiet: .milliseconds(20)) == .idle)
        #expect(ended.get())
    }

    /// "b" begins one poll after "a" ends: the waiter sees the idle gap (so a
    /// wait without a quiet window would return early) and "b" starts inside
    /// the 10 s quiet window. Time is a `ManualClock` the test advances, so
    /// how late a loaded machine runs anything cannot move "b" in or out of the
    /// window (#630; the wall-clock version failed at a load of 60-84). The
    /// waiter records whether "b" had ended when it returned.
    @Test func aLoadStartedDuringTheQuietWindowIsWaitedFor() async {
        let t = RenderReadinessTracker(isEnabled: true)
        let clock = ManualClock()
        let poll = Duration.seconds(1)
        let secondEnded = Mutex2(false)
        let returned = Mutex2(false)
        let first = t.begin("a")
        let waiter = Task.detached {
            let outcome = await t.waitUntilIdle(
                timeout: .seconds(300), quiet: .seconds(10), poll: poll, clock: clock)
            returned.set(true)
            return (outcome, secondEnded.get())
        }
        await clock.step(poll, until: { returned.get() })   // the waiter polls with "a" pending
        t.end(first)
        await clock.step(poll, until: { returned.get() })   // the idle gap a poll sees
        let second = t.begin("b")
        // Twice the quiet window passes with "b" pending: the wait must hold.
        for _ in 0..<20 { await clock.step(poll, until: { returned.get() }) }
        #expect(!returned.get(), "the wait returned while the load that began in its quiet window was pending")
        secondEnded.set(true)
        t.end(second)
        while !returned.get() { await clock.step(poll, until: { returned.get() }) }
        let (outcome, sawSecondEnd) = await waiter.value
        #expect(outcome == .idle)
        #expect(sawSecondEnd, "the wait returned while the load that began in its quiet window was still pending")
    }

    @Test func timeoutNamesThePendingLoads() async {
        let t = RenderReadinessTracker(isEnabled: true)
        _ = t.begin("history.projects")
        _ = t.begin("pace.series")
        let outcome = await t.waitUntilIdle(timeout: .milliseconds(120), quiet: .milliseconds(20))
        #expect(outcome == .timedOut(pending: ["history.projects", "pace.series"]))
    }

    @Test(arguments: [true, false])
    func taskNeverTouchesTheMainThread(enabled: Bool) async {
        let t = RenderReadinessTracker(isEnabled: enabled)
        // Called from a nonisolated context, as `askEngine` does.
        let callerOnMain = Task.detached { onMainThread() }
        #expect(await callerOnMain.value == false)
        let ranOnMain = await Task.detached { () -> Bool in
            let load = t.task("probe") { onMainThread() }
            return await load.value
        }.value
        #expect(ranOnMain == false)
        #expect(t.pendingLabels.isEmpty)
    }

    @Test func enabledTaskIsPendingUntilItFinishes() async {
        let t = RenderReadinessTracker(isEnabled: true)
        let gate = AsyncGate()
        let load = t.task("slow") { await gate.wait(); return 7 }
        #expect(t.pendingLabels == ["slow"])
        gate.open()
        #expect(await load.value == 7)
        #expect(t.pendingLabels.isEmpty)
    }
}

/// A clock that moves only when the test says. `sleep` returns once the
/// clock has been advanced to its deadline.
private final class ManualClock: Clock, @unchecked Sendable {
    struct Instant: InstantProtocol {
        var offset: Duration
        func advanced(by duration: Duration) -> Instant { Instant(offset: offset + duration) }
        func duration(to other: Instant) -> Duration { other.offset - offset }
        static func < (a: Instant, b: Instant) -> Bool { a.offset < b.offset }
    }
    private let state = Mutex3()
    var now: Instant { state.now() }
    var minimumResolution: Duration { .nanoseconds(1) }

    func sleep(until deadline: Instant, tolerance: Duration?) async throws {
        await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
            if !state.add(deadline, c) { c.resume() }
        }
    }

    /// Waits until a task sleeps on the clock (or `done`), then advances it
    /// by `by`. The wait polls real time but only for ordering: nothing it
    /// measures is a verdict.
    func step(_ by: Duration, until done: @Sendable () -> Bool) async {
        while !done() && !state.hasSleeper() { try? await Task.sleep(for: .milliseconds(1)) }
        state.advance(by)
    }
}

/// `ManualClock`'s lock-guarded state, kept out of the generic-heavy class.
private final class Mutex3: @unchecked Sendable {
    private let lock = NSLock()
    private var offset = Duration.zero
    private var sleepers: [(deadline: ManualClock.Instant, resume: CheckedContinuation<Void, Never>)] = []
    func now() -> ManualClock.Instant { lock.lock(); defer { lock.unlock() }; return .init(offset: offset) }
    /// False when the deadline has already passed (the caller resumes itself).
    func add(_ deadline: ManualClock.Instant, _ c: CheckedContinuation<Void, Never>) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard deadline.offset > offset else { return false }
        sleepers.append((deadline, c))
        return true
    }
    func hasSleeper() -> Bool { lock.lock(); defer { lock.unlock() }; return !sleepers.isEmpty }
    func advance(_ by: Duration) {
        lock.lock()
        offset += by
        let due = sleepers.filter { $0.deadline.offset <= offset }
        sleepers.removeAll { $0.deadline.offset <= offset }
        lock.unlock()
        for s in due { s.resume.resume() }
    }
}

private func onMainThread() -> Bool { Thread.isMainThread }

private final class Mutex2: @unchecked Sendable {
    private let lock = NSLock(); private var value: Bool
    init(_ v: Bool) { value = v }
    func set(_ v: Bool) { lock.lock(); value = v; lock.unlock() }
    func get() -> Bool { lock.lock(); defer { lock.unlock() }; return value }
}

private final class AsyncGate: @unchecked Sendable {
    private let lock = NSLock(); private var opened = false
    func open() { lock.lock(); opened = true; lock.unlock() }
    func isOpen() -> Bool { lock.lock(); defer { lock.unlock() }; return opened }
    func wait() async {
        while true {
            if isOpen() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
    }
}
