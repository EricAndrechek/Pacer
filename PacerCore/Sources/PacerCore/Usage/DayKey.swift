import Foundation

/// A day of this computer's time zone as the daemon writes it, `2026-12-18`.
public enum DayKey {
    public static func of(_ date: Date, in calendar: Calendar = .current) -> String {
        // By number, not by a formatter: always this calendar and these digits, whatever the
        // language and calendar of the Mac are.
        var gregorian = Calendar(identifier: .gregorian)
        gregorian.timeZone = calendar.timeZone
        let parts = gregorian.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", locale: Locale(identifier: "en_US_POSIX"),
                      parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }
}
