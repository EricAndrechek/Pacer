import Foundation
import Testing
@testable import PacerCore

@Suite("SafeInt: Double to Int without trapping")
struct SafeIntTests {
    @Test func nonFiniteAndHugeAreNil() {
        for d in [Double.nan, .infinity, -.infinity, .greatestFiniteMagnitude, -.greatestFiniteMagnitude,
                  9_223_372_036_854_775_808.0, 1e19] {
            #expect(Int(safe: d) == nil)
        }
    }

    @Test func normalValues() {
        #expect(Int(safe: 42.9) == 42)
        #expect(Int(safe: -42.9) == -42)
        #expect(Int(safe: 42.5, rounding: .toNearestOrAwayFromZero) == 43)
        #expect(Int(safe: 0.49, rounding: .toNearestOrAwayFromZero) == 0)
        #expect(Int(safe: 0.5, rounding: .toNearestOrAwayFromZero) == 1)
        #expect(Int(safe: -0.5, rounding: .toNearestOrAwayFromZero) == -1)
        #expect(Int(safe: -0.0) == 0)
        #expect(Int(safe: -9_223_372_036_854_775_808.0) == Int.min)
        #expect(Int(safe: 9_223_372_036_854_774_784.0) == 9_223_372_036_854_774_784)
    }

    @Test func fallbackAndText() {
        #expect(SafeInt.value(.nan, orElse: -1) == -1)
        #expect(SafeInt.value(7.9) == 7)
        #expect(SafeInt.text(.nan) == "nan")
        #expect(SafeInt.text(.infinity) == "inf")
        #expect(SafeInt.text(-.infinity) == "-inf")
        #expect(SafeInt.text(1e30) == "out of range")
        #expect(SafeInt.text(12.7) == "12")
        #expect(SafeInt.text(12.7, rounding: .toNearestOrAwayFromZero) == "13")
    }

    @Test func clickBucketSurvivesNonFiniteDelays() {
        #expect(FormatDrift.clickBucket(delaySeconds: .nan) == "gt1000")
        #expect(FormatDrift.clickBucket(delaySeconds: .infinity) == "gt1000")
        #expect(FormatDrift.clickBucket(delaySeconds: 0.01) == "lt50")
    }
}
