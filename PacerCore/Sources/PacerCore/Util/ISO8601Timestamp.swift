import Foundation

/// Parses the ISO-8601 timestamps Pacer stores as strings, for main-thread callers.
///
/// Why not `ISO8601DateFormatter`: its first `date(from:)` makes ICU build its
/// time-zone name tables (`TimeZoneFormat` / `TimeZoneGenericNames`), an
/// expensive one-time load that stalled the main thread for over 2 s (PACER-3A).
/// `Date.ISO8601FormatStyle` is swift-foundation's own parser and never goes
/// through ICU's time-zone names. Same accepted forms as
/// `[.withInternetDateTime]` with and without `.withFractionalSeconds`.
public enum ISO8601Timestamp {
    private static let fractional = Date.ISO8601FormatStyle(includingFractionalSeconds: true)
    private static let plain = Date.ISO8601FormatStyle(includingFractionalSeconds: false)

    /// Fractional seconds first (what `ScanCoordinator` writes), then without.
    public static func parse(_ raw: String) -> Date? {
        (try? fractional.parse(raw)) ?? (try? plain.parse(raw))
    }
}
