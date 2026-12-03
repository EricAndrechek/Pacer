import Foundation

/// A read made off the main thread whenever something asks, one at a time,
/// with the answer applied on the main actor (#505).
///
/// For observers of `UserDefaults.didChangeNotification` on the App Group
/// store. That notification fires on *every* write to the store, and the
/// telemetry send budget writes it every ten seconds or so while sending (and
/// hourly with the memory gauge, all night with the displays asleep). Reading
/// keys back can be a synchronous round trip to `cfprefsd`, and done on the
/// main thread it hung the app once (Sentry PACER-1S; `TelemetryController`
/// moved its toggle reads off main for it). The analytics settings watch read
/// about forty keys on main per write, and the analytics toggle and the
/// menu-bar chip check one each.
///
/// Asking while a read runs asks for one more after it, so the last change is
/// never missed and a burst of writes is two reads, not one per write.
@MainActor
public final class CoalescedRead<Value: Sendable> {
    private let read: @Sendable () -> Value
    private let apply: @MainActor (Value) -> Void
    private var running = false
    private var again = false
    /// Reads made so far, for tests.
    public private(set) var reads = 0
    private var idleWaiters: [CheckedContinuation<Void, Never>] = []

    public init(read: @escaping @Sendable () -> Value, apply: @escaping @MainActor (Value) -> Void) {
        self.read = read
        self.apply = apply
    }

    public func request() {
        guard !running else { again = true; return }
        running = true
        let read = self.read
        Task { @MainActor [weak self] in
            let value = await Task.detached(priority: .utility) { read() }.value
            guard let self else { return }
            self.reads += 1
            self.apply(value)
            self.running = false
            if self.again {
                self.again = false
                self.request()
            } else {
                let waiters = self.idleWaiters
                self.idleWaiters = []
                for waiter in waiters { waiter.resume() }
            }
        }
    }

    /// Returns once no read is running or asked for: every request made so
    /// far has been read and applied. At once when idle.
    public func idle() async {
        guard running else { return }
        await withCheckedContinuation { idleWaiters.append($0) }
    }
}
