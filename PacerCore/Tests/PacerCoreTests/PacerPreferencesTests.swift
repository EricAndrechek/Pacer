import Foundation
import Testing
@testable import PacerCore

/// Each on defaults of its own (`TestDefaults`), so that tests side by side cannot race on one
/// store.
@Suite("Preferences")
struct PacerPreferencesTests {

    @Test func pacerCountsInTheBackgroundUnlessToldNotTo() {
        let holder = TestDefaults()
        defer { holder.cleanup() }
        #expect(PacerPreferences.keepCounting(from: holder.defaults))
        holder.defaults.set(false, forKey: PacerPreferenceKeys.keepCounting)
        #expect(!PacerPreferences.keepCounting(from: holder.defaults))
        holder.defaults.set(true, forKey: PacerPreferenceKeys.keepCounting)
        #expect(PacerPreferences.keepCounting(from: holder.defaults))
    }
}
