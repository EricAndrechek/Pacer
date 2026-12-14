import Foundation

extension Calendar {
    /// The Gregorian calendar in the Mac's current time zone: what every date
    /// KEY ("2026-12-13"), stored day and sent value is built and read with.
    /// `Calendar.current` follows the Mac's calendar setting, and on an Islamic,
    /// Buddhist, Japanese or Persian one its year, month and day components are
    /// not Gregorian (a Hijri Mac sent `install.first_seen = 1448-07-03`, #650).
    /// User-facing display stays on the current calendar and locale.
    public static var pacerGregorian: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone.current
        return c
    }
}
