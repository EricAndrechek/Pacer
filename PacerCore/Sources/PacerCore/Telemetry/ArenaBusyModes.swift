import Foundation
import Synchronization

/// When the forecast arena was allowed a whole core (`full`) or several
/// (`multi`), over the last day. `MetricKitCPUClassifier` asks it about the
/// minutes a CPU report covers (#670): the report reaches Pacer after those
/// minutes, and by then the arena may be back at its everyday share.
///
/// Only the busy modes are kept (`ArenaBudgetPolicy.telemetryName`). `fifth`
/// and `paused` never excuse a report, so they only end a span.
public struct ArenaBusyModes: Codable, Equatable, Sendable {

    public struct Span: Codable, Equatable, Sendable {
        public var mode: String
        public var from: Date
        /// nil while the mode lasts.
        public var to: Date?
    }

    /// Oldest first; only the last can be open.
    public private(set) var spans: [Span] = []

    static let modes = ["full", "multi"]
    /// Reports arrive minutes after the CPU they describe, or at the next
    /// launch. One older than this is judged as if the arena had been idle.
    static let kept: TimeInterval = 24 * 3600
    /// A backstop for a Mac whose mode will not settle; a day is about sixty.
    static let most = 200

    public init() {}

    /// The arena is in `mode` from `now`. True when that changed the record:
    /// not for the mode it already holds, nor for a cheap mode after another.
    public mutating func note(_ mode: String, at now: Date) -> Bool {
        let busy = Self.modes.contains(mode)
        if let open = spans.last, open.to == nil {
            if open.mode == mode { return false }
            end(at: now)
        } else if !busy {
            return false
        }
        if busy { spans.append(Span(mode: mode, from: now, to: nil)) }
        spans.removeAll { $0.to.map { now.timeIntervalSince($0) > Self.kept } ?? false }
        spans = Array(spans.suffix(Self.most))
        return true
    }

    /// End the open span, if there is one.
    public mutating func end(at now: Date) {
        guard let open = spans.last, open.to == nil else { return }
        spans[spans.count - 1].to = max(open.from, now)
    }

    /// How many seconds of `window` the arena was in `mode`; 0 when nothing is
    /// known about them.
    public func seconds(of mode: String, in window: DateInterval) -> Double {
        spans.filter { $0.mode == mode }.reduce(0) { total, span in
            let from = max(span.from, window.start), to = min(span.to ?? .distantFuture, window.end)
            return total + max(0, to.timeIntervalSince(from))
        }
    }
}

/// The app's `ArenaBusyModes`, saved so that a report delivered after a
/// relaunch is still judged by what the arena was doing.
///
/// Written when a busy mode starts or ends (about a hundred times a day on a
/// Mac that comes and goes), never per cycle, in the app's private defaults,
/// which no view and no observer watches.
public final class ArenaBusyModeLog: @unchecked Sendable {  // UserDefaults is thread-safe

    public static let shared = ArenaBusyModeLog(store: PacerPreferences.privateStore)
    static let key = "telemetry.arenaBusyModes"

    private let store: UserDefaults
    private let started: Date
    /// nil until first used: the read is not done at launch, on main.
    private let state = Mutex<ArenaBusyModes?>(nil)

    /// - Parameter started: when this process did. A span the last one left
    ///   open ended by then; nothing recorded when it really ended.
    public init(store: UserDefaults, started: Date = Date()) {
        self.store = store
        self.started = started
    }

    /// The governor's mode, as it changes (`ArenaBudgetGovernor.onModeChange`).
    public func note(_ mode: String, at now: Date = Date()) {
        state.withLock { state in
            var modes = state ?? load()
            let changed = modes.note(mode, at: now)
            state = modes
            if changed, let data = try? JSONEncoder().encode(modes) { store.set(data, forKey: Self.key) }
        }
    }

    public var modes: ArenaBusyModes {
        state.withLock { state in
            let modes = state ?? load()
            state = modes
            return modes
        }
    }

    private func load() -> ArenaBusyModes {
        var modes = store.data(forKey: Self.key)
            .flatMap { try? JSONDecoder().decode(ArenaBusyModes.self, from: $0) } ?? ArenaBusyModes()
        modes.end(at: started)
        return modes
    }
}
