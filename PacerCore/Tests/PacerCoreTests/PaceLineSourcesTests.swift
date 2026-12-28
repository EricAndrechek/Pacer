import AppKit
import Foundation
import SwiftUI
import Testing
@testable import PacerCore
@testable import PacerUI

/// Several sources tell of one limit, seconds apart, and not all of them are as quick: the line of
/// a limit that only rose has to rise.
@Suite("Pace line of several sources")
@MainActor
struct PaceLineSourcesTests {

    private static let week: TimeInterval = 7 * 86_400
    private static let resets = Date(timeIntervalSince1970: 1_799_056_800)
    private static var start: Date { resets.addingTimeInterval(-week) }

    private static func at(_ seconds: Double) -> Date { start.addingTimeInterval(seconds) }

    private static func line(_ readings: [(Double, Double)], used: Double, now: Double) -> PaceChartView.Data {
        .cycle(
            of: readings.map { PaceReading(at: at($0.0), percent: $0.1, resetsAt: resets) },
            usedPct: used, resetsAt: resets, duration: week, now: at(now))
    }

    /// As on 2026-12-28: a week that went from 0 to 84% in its seventh hour and those after it, read
    /// every two minutes by one source, and a second or two later by one that is a point behind.
    private static let two: [(Double, Double)] = (0..<100).flatMap { nth -> [(Double, Double)] in
        let time = 24_000 + Double(nth) * 200
        let used = (Double(nth) * 0.85).rounded(.down)
        return [(time, used), (time + 1.5, max(0, used - 1))]
    }

    @Test func aSourceThatIsAPointBehindIsNoFall() {
        let line = Self.line(Self.two, used: 84, now: 44_000)
        let values = line.points.map(\.value)
        #expect(zip(values, values.dropFirst()).allSatisfy { $0 <= $1 })
        #expect(values.first == 0 && values.last == 84)
        #expect(line.runs.count == 1)
    }

    @Test func noTwoPointsAreNearerThanAPixel() {
        // Without the rule for late ones: each a second after the other, and rising.
        let rising = (0..<150).flatMap { nth -> [(Double, Double)] in
            let (time, used) = (Double(nth) * 300, Double(nth) * 0.5)
            return [(time, used), (time + 1, used + 0.4)]
        }
        let times = Self.line(rising, used: 75, now: 45_000).points.map(\.time)
        #expect(zip(times, times.dropFirst()).allSatisfy { $1.timeIntervalSince($0) >= Self.week / 1000 })
        // The end that it is drawn on to, some seconds later, is as high as the last one.
        let later = Self.line([(1000, 5), (5000, 6)], used: 7, now: 5010).reaching(Self.at(5020))
        #expect(later.points.map(\.value) == [5, 7, 7])
    }

    @Test func aLimitGivenBackFalls() {
        // It is read low, and stays there.
        let given = Self.line([(1000, 60), (4000, 61), (7000, 2), (10_000, 3), (13_000, 5)], used: 5, now: 13_000)
        #expect(given.points.map(\.value) == [60, 61, 2, 3, 5])
        // Also when that was a minute ago.
        #expect(Self.line([(1000, 60), (4000, 2)], used: 2, now: 4060).points.map(\.value) == [60, 2, 2])
        // One lower reading that the limit now does not go by is late.
        #expect(Self.line([(1000, 60), (4000, 59)], used: 60, now: 4060).points.map(\.value) == [60, 60])
        // However long nothing is read after it.
        #expect(Self.line([(1000, 60), (2000, 59)], used: 60, now: 9000).points.map(\.value) == [60, 60])
    }

    @Test func aStepBeforeALongPauseStaysAStep() {
        let line = Self.line([(1000, 10), (1010, 40), (2700, 41)], used: 41, now: 2700)
        #expect(line.points.map(\.value) == [10, 40, 41])
        #expect(line.points[1].time == Self.at(1000 + Self.week / 1000))
    }

    /// What it looks like: nothing of the line may be above where the limit stands.
    @Test func nothingIsDrawnAboveTheLimitsLevel() throws {
        let line = Self.line(Self.two, used: 84, now: 44_000)
        let height = 160.0
        let view = PaceChartView(data: line).frame(width: 800, height: height).background(.black)
            .environment(\.colorScheme, .dark)
        let renderer = ImageRenderer(content: view)
        renderer.scale = 1
        let image = NSBitmapImageRep(cgImage: try #require(renderer.cgImage))
        if let folder = ProcessInfo.processInfo.environment["PACER_LINE_PICTURE"] {
            try image.representation(using: .png, properties: [:])?.write(to: URL(filePath: folder))
        }
        var highest = image.pixelsHigh
        for y in 0..<image.pixelsHigh {
            for x in 0..<(image.pixelsWide / 4) {
                guard let color = image.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                if color.redComponent > 0.6, color.blueComponent < 0.5 { highest = min(highest, y) }
            }
        }
        // 84 of 100, less half the dot at its end; the axis below takes some of the height. The comb
        // went up to a sixteenth of it.
        #expect(Double(highest) > height * 0.1, "drawn up to \(highest)")
    }
}
