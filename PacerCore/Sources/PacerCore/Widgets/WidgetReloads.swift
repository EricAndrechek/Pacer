import Foundation

/// Passes a request for a widget on: the first one at once, so that it is fresh as soon as work
/// begins again, and those that come soon after it as one, when the interval is over.
@MainActor
public final class WidgetReloads {
    private let interval: (String) -> Duration
    private let send: (String) -> Void
    private var sent: [String: ContinuousClock.Instant] = [:]
    private var waiting: [String: Task<Void, Never>] = [:]

    public init(interval: @escaping (String) -> Duration = WidgetReloads.usual, send: @escaping (String) -> Void) {
        self.interval = interval
        self.send = send
    }

    /// A person who has the dashboard beside a widget expects them to agree within seconds. The
    /// session is what somebody looks at while it runs, and today's bar can lag for a minute.
    public nonisolated static func usual(_ kind: String) -> Duration {
        kind == WidgetKinds.liveSession ? .seconds(15) : .seconds(60)
    }

    public func request(_ kind: String) {
        guard waiting[kind] == nil else { return }
        let left = sent[kind].map { interval(kind) - $0.duration(to: .now) } ?? .zero
        guard left > .zero else { return pass(kind) }
        waiting[kind] = Task { [weak self] in
            try? await Task.sleep(for: left)
            self?.waiting[kind] = nil
            self?.pass(kind)
        }
    }

    private func pass(_ kind: String) {
        sent[kind] = .now
        send(kind)
    }
}
