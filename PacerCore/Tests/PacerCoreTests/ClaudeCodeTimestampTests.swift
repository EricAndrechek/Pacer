import Foundation
import Testing
@testable import PacerCore

/// `JSONLLineParser.claudeCodeTimestamp` reads Claude Code's timestamp shape
/// without `ISO8601DateFormatter`. It must give the formatter's `Date` bit for
/// bit, or every stored `sampledAt` (and with it each turn's hour and day)
/// would move; and it must leave every other shape to the formatter.
@Suite("Claude Code timestamps")
struct ClaudeCodeTimestampTests {

    static func same(_ a: Date?, _ b: Date?) -> Bool {
        a?.timeIntervalSinceReferenceDate.bitPattern == b?.timeIntervalSinceReferenceDate.bitPattern
    }

    static func stamp(_ year: Int, _ month: Int, _ day: Int, _ h: Int, _ m: Int, _ s: Int, _ ms: Int) -> String {
        String(format: "%04d-%02d-%02dT%02d:%02d:%02d.%03dZ", year, month, day, h, m, s, ms)
    }

    /// Month ends and starts across the whole range (leap days, centuries,
    /// 2000 and 2100), every day of 2024-2027, and seeded random instants:
    /// the direct read and the formatter agree to the bit.
    @Test func readsWhatTheFormatterReads() {
        var stamps: [String] = []
        for year in 1970...2199 {
            for month in 1...12 {
                for day in [1, 28, 29, 30, 31] {
                    stamps.append(Self.stamp(year, month, day, 0, 0, 0, 0))
                    stamps.append(Self.stamp(year, month, day, 23, 59, 59, 999))
                }
            }
        }
        let utc = TimeZone(identifier: "UTC")!
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = utc
        var day = calendar.date(from: DateComponents(year: 2024, month: 1, day: 1))!
        let end = calendar.date(from: DateComponents(year: 2028, month: 1, day: 1))!
        var rng = TranscriptLineReaderTests.SplitMix64(state: 1970)
        while day < end {
            let c = calendar.dateComponents([.year, .month, .day], from: day)
            stamps.append(Self.stamp(c.year!, c.month!, c.day!, Int.random(in: 0..<24, using: &rng),
                                     Int.random(in: 0..<60, using: &rng), Int.random(in: 0..<60, using: &rng),
                                     Int.random(in: 0..<1000, using: &rng)))
            day = calendar.date(byAdding: .day, value: 1, to: day)!
        }
        for _ in 0..<3000 {
            stamps.append(Self.stamp(Int.random(in: 1970...2199, using: &rng), Int.random(in: 1...12, using: &rng),
                                     Int.random(in: 1...28, using: &rng), Int.random(in: 0..<24, using: &rng),
                                     Int.random(in: 0..<60, using: &rng), Int.random(in: 0..<60, using: &rng),
                                     Int.random(in: 0..<1000, using: &rng)))
        }
        var read = 0, differ: [String] = []
        for s in stamps {
            let formatter = JSONLLineParser.parseTimestampWithFormatter(s)
            if let direct = JSONLLineParser.claudeCodeTimestamp(s) {
                read += 1
                if !Self.same(direct, formatter) { differ.append(s) }
            } else {
                // Only a date that does not exist is left to the formatter.
                #expect(s.contains("-02-29") || s.contains("-02-30") || s.contains("-02-31")
                        || s.contains("-04-31") || s.contains("-06-31") || s.contains("-09-31")
                        || s.contains("-11-31"), "\(s)")
            }
            #expect(Self.same(JSONLLineParser.parseTimestampForImport(s), formatter), "\(s)")
        }
        #expect(differ.isEmpty, "\(differ.prefix(5))")
        #expect(read > 25_000)
    }

    /// Anything but the exact shape goes to the formatter, and comes back as
    /// the formatter reads it (a date, or nil).
    @Test func leavesEveryOtherShapeToTheFormatter() {
        let others = [
            "2026-03-01T12:00:00Z",              // no fraction
            "2026-03-01T12:00:00.5Z",            // one fractional digit
            "2026-03-01T12:00:00.123456Z",       // six
            "2026-03-01T14:00:00.000+02:00",     // an offset
            "2026-03-01T12:00:00.000z",          // lower-case zone
            "2026-03-01 12:00:00.000Z",          // a space for the T
            "2026-02-30T12:00:00.000Z",          // no such day
            "2100-02-29T12:00:00.000Z",          // not a leap year
            "2026-03-01T24:00:00.000Z",          // hour 24
            "2026-03-01T23:59:60.000Z",          // a leap second
            "1969-12-31T23:59:59.999Z",          // before the range
            "2200-01-01T00:00:00.000Z",          // after it
            "２026-03-01T12:00:00.000Z",          // a non-ASCII digit
            "",
        ]
        for s in others {
            #expect(JSONLLineParser.claudeCodeTimestamp(s) == nil, "\(s)")
            #expect(Self.same(JSONLLineParser.parseTimestampForImport(s),
                              JSONLLineParser.parseTimestampWithFormatter(s)), "\(s)")
        }
        // A leap day in a leap year is the shape, and read directly.
        #expect(Self.same(JSONLLineParser.claudeCodeTimestamp("2024-02-29T08:30:15.250Z"),
                          JSONLLineParser.parseTimestampWithFormatter("2024-02-29T08:30:15.250Z")))
    }
}
