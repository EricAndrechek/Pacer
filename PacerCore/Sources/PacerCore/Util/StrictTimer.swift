import Dispatch
import Foundation
import Synchronization

/// Timers for the data path: the ones that start a scan, a poll or a snapshot
/// build, which have to fire while macOS has App-Napped Pacer (#598).
///
/// An ordinary timer may be put off by the system, and `dispatch/source.h`
/// says by how much: "The lower limit to the allowable delay may vary with
/// process state such as visibility of application UI." A napped app is that
/// state, and timer throttling is one of App Nap's three measures. The same
/// header says what a strict timer changes: "the system will make a best
/// effort to strictly observe the provided 'leeway' value even if it is
/// smaller than the current lower limit." `Task.sleep` and `asyncAfter` have
/// no such flag, which is why the data path's waits go through here.
///
/// **Only for the data path.** The header's caution stands: a strict timer
/// "may override power-saving techniques employed by the system and cause
/// higher power consumption, so it must be used with care and only when
/// absolutely necessary." Everything drawn keeps its ordinary timers, and
/// every wait here passes a leeway the system may still use to batch it.
public enum StrictTimer {

    /// A tenth of the wait, between 50 ms and 5 s: tight enough that a nap
    /// cannot stretch it, loose enough for the system to batch wakeups.
    public static func defaultLeeway(for seconds: TimeInterval) -> DispatchTimeInterval {
        .milliseconds(Int(min(5, max(0.05, seconds / 10)) * 1000))
    }

    /// The queue the timer fires on follows the caller: a timer on a utility
    /// queue made a `.medium` task wait for a utility thread before it could
    /// resume, which undid the data path's priority raise (#608).
    public static func queueQoS(for priority: TaskPriority) -> DispatchQoS.QoSClass {
        switch priority.rawValue {
        case TaskPriority.high.rawValue...: .userInitiated
        case TaskPriority.medium.rawValue...: .default
        case TaskPriority.low.rawValue...: .utility
        default: .background
        }
    }

    /// Suspend for `seconds`. Throws `CancellationError` at once if the task
    /// is, or becomes, cancelled, as `Task.sleep` does.
    public static func sleep(seconds: TimeInterval, leeway: DispatchTimeInterval? = nil) async throws {
        try Task.checkCancellation()
        guard seconds > 0 else { return }
        let waiter = Waiter()
        // Read once, here: inside the continuation body the priority is the
        // caller's too, but this says where the choice is made.
        let qos = queueQoS(for: Task.currentPriority)
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                waiter.start(seconds: seconds, leeway: leeway ?? defaultLeeway(for: seconds),
                             qos: qos, continuation: continuation)
            }
        } onCancel: {
            waiter.cancel()
        }
    }

    /// Run `item` on `queue` after `delay`, as `asyncAfter` would but on a
    /// strict timer. Cancelling the item still stops it: a cancelled item's
    /// `perform` does nothing.
    public static func after(_ delay: TimeInterval, on queue: DispatchQueue, leeway: DispatchTimeInterval? = nil,
                             execute item: DispatchWorkItem) {
        guard delay > 0 else {
            queue.async(execute: item)
            return
        }
        let box = TimerBox(DispatchSource.makeTimerSource(flags: .strict, queue: queue), item: item)
        box.timer.schedule(deadline: .now() + delay, repeating: .never,
                           leeway: leeway ?? defaultLeeway(for: delay))
        // The handler holds the timer until it has fired, then lets it go.
        box.timer.setEventHandler {
            box.item?.perform()
            box.timer.cancel()
        }
        box.timer.resume()
    }

    /// A dispatch timer and a work item are safe to use from any thread; their
    /// types do not all say so to every compiler this builds with.
    private final class TimerBox: @unchecked Sendable {
        let timer: DispatchSourceTimer
        let item: DispatchWorkItem?
        init(_ timer: DispatchSourceTimer, item: DispatchWorkItem? = nil) {
            self.timer = timer
            self.item = item
        }
    }

    /// One sleep: a timer and the continuation it resumes, exactly once,
    /// whichever of the timer and a cancellation comes first.
    private final class Waiter: Sendable {
        private struct State {
            var continuation: CheckedContinuation<Void, any Error>?
            var timer: TimerBox?
            var cancelled = false
        }

        private let state = Mutex(State())

        func start(seconds: TimeInterval, leeway: DispatchTimeInterval, qos: DispatchQoS.QoSClass,
                   continuation: CheckedContinuation<Void, any Error>) {
            // Cancelled before the continuation existed: the handler has run
            // already and found nothing to resume.
            let cancelledAlready = state.withLock { s -> Bool in
                if s.cancelled { return true }
                s.continuation = continuation
                return false
            }
            if cancelledAlready {
                continuation.resume(throwing: CancellationError())
                return
            }
            let box = TimerBox(DispatchSource.makeTimerSource(flags: .strict, queue: .global(qos: qos)))
            box.timer.schedule(deadline: .now() + seconds, repeating: .never, leeway: leeway)
            box.timer.setEventHandler { [self] in finish(throwing: nil) }
            box.timer.resume()
            // Cancelled between the two locks: it was resumed there, and this
            // timer has nothing left to do.
            let stale = state.withLock { s -> Bool in
                if s.continuation == nil { return true }
                s.timer = box
                return false
            }
            if stale { box.timer.cancel() }
        }

        func cancel() {
            state.withLock { $0.cancelled = true }
            finish(throwing: CancellationError())
        }

        private func finish(throwing error: (any Error)?) {
            let continuation = state.withLock { s -> CheckedContinuation<Void, any Error>? in
                s.timer?.timer.cancel()
                s.timer = nil
                defer { s.continuation = nil }
                return s.continuation
            }
            if let error { continuation?.resume(throwing: error) } else { continuation?.resume() }
        }
    }
}
