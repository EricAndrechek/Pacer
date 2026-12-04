import Foundation
import Testing
@testable import PacerCore

@MainActor
@Suite struct FeedbackDraftStoreTests {
    private func store(_ defaults: TestDefaults, debounce: Duration = .milliseconds(40)) -> FeedbackDraftStore {
        FeedbackDraftStore(store: defaults.defaults, debounce: debounce)
    }

    @Test func draftWrittenByOneInstanceIsRestoredByANewOne() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(message: "a long idea", email: "sam@example.com")
        first.flush()
        let second = store(defaults)
        #expect(second.restoredMessage == "a long idea")
        #expect(second.restoredEmail == "sam@example.com")
        #expect(second.hasRestoredDraft)
    }

    @Test func clearedAfterASuccessfulSend() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(message: "sent", email: "")
        first.flush()
        first.clear()
        first.flush() // the window closing after the send writes nothing
        #expect(!store(defaults).hasRestoredDraft)
    }

    @Test func aFailedSendKeepsTheDraft() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(message: "still here", email: "")
        first.flush()
        // A failed send calls nothing on the store.
        #expect(store(defaults).restoredMessage == "still here")
    }

    @Test func debounceCoalescesWrites() async throws {
        let defaults = TestDefaults(prefix: "draft")
        let draft = store(defaults, debounce: .milliseconds(80))
        for index in 0..<20 { draft.update(message: String(repeating: "x", count: index + 1), email: "") }
        #expect(draft.writeCount == 0)
        try await Task.sleep(for: .milliseconds(400))
        #expect(draft.writeCount == 1)
        #expect(store(defaults).restoredMessage.count == 20)
    }

    @Test func emptiedBoxLeavesNothingToRestore() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(message: "typed", email: "")
        first.flush()
        first.update(message: "", email: "")
        first.flush()
        #expect(!store(defaults).hasRestoredDraft)
    }
}
