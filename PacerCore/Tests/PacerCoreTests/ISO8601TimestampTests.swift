import Foundation
import Testing
@testable import PacerCore

@Suite("ISO8601Timestamp")
struct ISO8601TimestampTests {
    private func legacy(_ raw: String) -> Date? {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = f.date(from: raw) { return d }
        f.formatOptions = [.withInternetDateTime]
        return f.date(from: raw)
    }

    @Test("matches ISO8601DateFormatter", arguments: [
        "2026-12-03T10:15:30.123Z",
        "2026-12-03T10:15:30Z",
        "2026-12-03T10:15:30+00:00",
        "2026-12-03T12:15:30.500+02:00",
        "not a date",
        "",
    ])
    func matchesLegacy(raw: String) {
        let new = ISO8601Timestamp.parse(raw)
        let old = legacy(raw)
        // The two parsers round a fractional second differently in the last
        // float bit (.123 vs .1229999), so compare to a microsecond.
        switch (new, old) {
        case let (n?, o?): #expect(abs(n.timeIntervalSince(o)) < 1e-6)
        case (nil, nil): break
        default: Issue.record("parsers disagree on \(raw): \(String(describing: new)) vs \(String(describing: old))")
        }
    }

    @Test func fractionalValue() {
        #expect(ISO8601Timestamp.parse("2026-12-03T10:15:30.250Z")?.timeIntervalSince1970
                == 1_796_292_930.25)
    }

    @Test func garbageIsNil() {
        #expect(ISO8601Timestamp.parse("garbage") == nil)
    }

    @Test func roundTripsTheWriter() {
        let now = Date(timeIntervalSince1970: 1_796_292_930.123)
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let parsed = ISO8601Timestamp.parse(f.string(from: now))
        #expect(abs((parsed ?? .distantPast).timeIntervalSince(now)) < 0.001)
    }
}
