import Foundation
import Testing
@testable import PacerCore

/// Each on defaults of its own (`TestDefaults`), so that tests side by side cannot race on one
/// store.
@Suite("Preferences")
struct PacerPreferencesTests {

    @Test func pacerCountsInTheBackgroundOnceSomebodySaysSo() {
        let holder = TestDefaults()
        defer { holder.cleanup() }
        #expect(!PacerPreferences.keepCounting(from: holder.defaults))
        holder.defaults.set(true, forKey: PacerPreferenceKeys.keepCounting)
        #expect(PacerPreferences.keepCounting(from: holder.defaults))
        holder.defaults.set(false, forKey: PacerPreferenceKeys.keepCounting)
        #expect(!PacerPreferences.keepCounting(from: holder.defaults))
    }

    @Test func setupIsDueUntilSomebodyAnswers() {
        let holder = TestDefaults()
        defer { holder.cleanup() }
        #expect(SetupState.now(in: holder.defaults) == .due)
        SetupState.later.keep(in: holder.defaults)
        #expect(SetupState.now(in: holder.defaults) == .later)
        SetupState.done.keep(in: holder.defaults)
        #expect(SetupState.now(in: holder.defaults) == .done)
        holder.defaults.set("of a newer Pacer", forKey: PacerPreferenceKeys.setup)
        #expect(SetupState.now(in: holder.defaults) == .due)
    }
}
