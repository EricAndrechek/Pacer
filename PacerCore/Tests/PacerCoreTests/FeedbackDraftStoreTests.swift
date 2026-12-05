import PacerTestSandbox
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
        first.update(.init(message: "a long idea", email: "sam@example.com"))
        first.flush()
        let second = store(defaults)
        #expect(second.restoredMessage == "a long idea")
        #expect(second.restoredEmail == "sam@example.com")
        #expect(second.hasRestoredDraft)
    }

    @Test func clearedAfterASuccessfulSend() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(.init(message: "sent"))
        first.flush()
        first.clear()
        first.flush() // the window closing after the send writes nothing
        #expect(!store(defaults).hasRestoredDraft)
    }

    @Test func aFailedSendKeepsTheDraft() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(.init(message: "still here"))
        first.flush()
        // A failed send calls nothing on the store.
        #expect(store(defaults).restoredMessage == "still here")
    }

    @Test func debounceCoalescesWrites() async throws {
        let defaults = TestDefaults(prefix: "draft")
        let draft = store(defaults, debounce: .milliseconds(80))
        for index in 0..<20 { draft.update(.init(message: String(repeating: "x", count: index + 1))) }
        #expect(draft.writeCount == 0)
        // Wait for the debounced write, up to a generous deadline: a loaded CI
        // runner can delay the 80 ms timer far past any fixed sleep. Then give
        // a straggler time to show up, so "exactly one" is really checked.
        let deadline = ContinuousClock.now + .seconds(20)
        while draft.writeCount == 0, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(25))
        }
        try await Task.sleep(for: .milliseconds(300))
        #expect(draft.writeCount == 1)
        #expect(store(defaults).restoredMessage.count == 20)
    }

    @Test func emptiedBoxLeavesNothingToRestore() {
        let defaults = TestDefaults(prefix: "draft")
        let first = store(defaults)
        first.update(.init(message: "typed"))
        first.flush()
        first.update(.init())
        first.flush()
        #expect(!store(defaults).hasRestoredDraft)
    }

    private func tempFile(_ name: String) throws -> URL {
        let dir = TestSandbox.root.appendingPathComponent("draft-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name)
        try Data("fixture".utf8).write(to: url)
        return url
    }

    @Test func attachmentsKindAndWindowChoiceAreRestored() throws {
        let defaults = TestDefaults(prefix: "draft")
        let file = try tempFile("notes.txt")
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        let first = store(defaults)
        first.update(.init(message: "m", kind: .problem, files: [file], includeWindow: true))
        first.flush()
        let second = store(defaults)
        #expect(second.restoredFiles == [file])
        #expect(second.droppedFileCount == 0)
        #expect(second.restoredKind == .problem)
        #expect(second.restoredIncludeWindow)
    }

    @Test func aMissingAttachmentIsDroppedAndCounted() throws {
        let defaults = TestDefaults(prefix: "draft")
        let kept = try tempFile("kept.txt")
        let gone = try tempFile("gone.txt")
        defer { try? FileManager.default.removeItem(at: kept.deletingLastPathComponent()) }
        let first = store(defaults)
        first.update(.init(message: "m", files: [gone, kept]))
        first.flush()
        try FileManager.default.removeItem(at: gone)
        let second = store(defaults)
        #expect(second.restoredFiles == [kept])
        #expect(second.droppedFileCount == 1)
    }

    @Test func attachmentsAloneAreADraft() throws {
        let defaults = TestDefaults(prefix: "draft")
        let file = try tempFile("a.txt")
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        let first = store(defaults)
        first.update(.init(files: [file]))
        first.flush()
        #expect(store(defaults).hasRestoredDraft)
    }

    @Test func clearForgetsEverything() throws {
        let defaults = TestDefaults(prefix: "draft")
        let file = try tempFile("a.txt")
        defer { try? FileManager.default.removeItem(at: file.deletingLastPathComponent()) }
        let first = store(defaults)
        first.update(.init(message: "m", email: "e@example.com", kind: .other, files: [file], includeWindow: true))
        first.flush()
        first.clear()
        let second = store(defaults)
        #expect(!second.hasRestoredDraft)
        #expect(second.restoredFiles.isEmpty)
        #expect(second.restoredKind == .idea)
        #expect(!second.restoredIncludeWindow)
    }
}
