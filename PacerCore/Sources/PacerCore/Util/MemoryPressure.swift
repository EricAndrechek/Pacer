import Darwin
import Foundation

/// How short of memory macOS says this Mac is, for what is said of a hang.
///
/// The kernel's own verdict, not a reading of "free" memory: macOS keeps free
/// memory low on purpose (a healthy Mac often shows a few hundred MB free, the
/// rest being file cache and compressed pages), so a free-memory threshold
/// would call most Macs starved. `.warning` and `.critical` are what the system
/// itself means by pressure, and they arrive as dispatch events.
///
/// Read `level` from any thread. A source only reports changes, so the current
/// level is seeded from `kern.memorystatus_vm_pressure_level` at creation.
public final class MemoryPressure: @unchecked Sendable {
    public enum Level: Int, Sendable, Comparable, CaseIterable {
        case normal = 0, warning, critical

        public static func < (a: Level, b: Level) -> Bool { a.rawValue < b.rawValue }

        /// The name for logs and telemetry.
        public var name: String {
            switch self {
            case .normal: return "normal"
            case .warning: return "warning"
            case .critical: return "critical"
            }
        }
    }

    /// A test process reads normal whatever the machine is doing.
    public static let shared = MemoryPressure(watching: !PacerPreferences.isTestProcess)

    private let lock = NSLock()
    // Guarded by `lock`.
    private var current: Level
    private var source: DispatchSourceMemoryPressure?

    /// - Parameter watching: false for a test, which drives it with `set`.
    public init(watching: Bool = false) {
        current = watching ? Self.kernelLevel() : .normal
        guard watching else { return }
        let source = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical],
                                                             queue: .global(qos: .utility))
        source.setEventHandler { [weak self, weak source] in
            guard let self, let event = source?.data else { return }
            self.set(event.contains(.critical) ? .critical : event.contains(.warning) ? .warning : .normal)
        }
        self.source = source
        source.activate()
    }

    deinit { source?.cancel() }

    /// The level now.
    public var level: Level { lock.withLock { current } }

    func set(_ next: Level) { lock.withLock { current = next } }

    /// The kernel's current level: 1 normal, 2 warning, 4 critical. Anything
    /// unreadable counts as normal, so a failed read never holds work back.
    static func kernelLevel() -> Level {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname("kern.memorystatus_vm_pressure_level", &value, &size, nil, 0) == 0 else { return .normal }
        return value >= 4 ? .critical : value >= 2 ? .warning : .normal
    }
}
