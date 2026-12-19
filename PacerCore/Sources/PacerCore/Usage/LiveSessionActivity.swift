import Foundation

/// Whether an agent is at work, by how long ago a session was last used. One definition, so that
/// a widget, a card and the menu bar do not disagree.
///
/// The hour catches a session whose person is thinking between two messages.
public enum LiveSessionActivity: Sendable {
    case active
    case recent
    case idle

    /// Active when the last sample is ≤ 5 minutes old.
    public static let activeThreshold: TimeInterval = 300
    /// Recent when the last sample is ≤ 1 hour old.
    public static let recentThreshold: TimeInterval = 3600

    /// Classify based on the wall-clock age of the last sample. `now`
    /// is injectable for tests; production callers omit it (`PacerClock`).
    public static func from(lastSeen: Date, now: Date = PacerClock.now) -> LiveSessionActivity {
        let age = now.timeIntervalSince(lastSeen)
        if age <= activeThreshold { return .active }
        if age <= recentThreshold { return .recent }
        return .idle
    }

    /// Human-readable label for UI ("active", "recent", "idle").
    public var label: String {
        switch self {
        case .active: return "active"
        case .recent: return "recent"
        case .idle:   return "idle"
        }
    }
}
