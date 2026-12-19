import Synchronization

/// Carries a task's cancellation to the connection that works for it, which may not be there yet.
final class Cancellation: Sendable {
    private let state = Mutex<(cancelled: Bool, line: SocketLine?)>((false, nil))

    var isCancelled: Bool { state.withLock { $0.cancelled } }

    /// From now on a cancellation ends `line`. Throws when it came already.
    func of(_ line: SocketLine) throws {
        let cancelled = state.withLock { state in
            state.line = line
            return state.cancelled
        }
        if cancelled { throw CancellationError() }
    }

    func callAsFunction() {
        let line = state.withLock { state in
            state.cancelled = true
            return state.line
        }
        line?.cancel()
    }
}
