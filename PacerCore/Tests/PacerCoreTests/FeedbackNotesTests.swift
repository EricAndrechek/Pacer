import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

/// The lines of `pacer feedback` that the app passes on. The program writes them
/// (`core/crates/pacer/src/gate/feedback.rs`).
@Suite("What pacer feedback leaves for the app")
struct FeedbackNotesTests {
    private let file = TestSandbox.root.appending(path: "feedback-\(UUID().uuidString).jsonl")

    private func add(_ text: String) throws {
        let before = (try? Data(contentsOf: file)) ?? Data()
        try (before + Data(text.utf8)).write(to: file)
    }

    private static let marked = """
    {"ts":"2026-12-19T10:00:00Z","text":"no --weekly","version":"1.0.0","cwd":"/Users/acme/x","lastVerdict":{"status":"paused"},"send":true}

    """

    @Test func onlyWhatIsMarkedIsPassedOn() throws {
        try add(#"{"text":"kept here","lastVerdict":{"status":"go"}}"# + "\n")
        try add(Self.marked)
        try add("no JSON\n")
        try add(#"{"text":"said no","send":false}"# + "\n")
        let (notes, end) = try FeedbackNotes(file: file).after(0)
        #expect(notes.map(\.text) == ["no --weekly"])
        #expect(notes.first?.verdict == "paused")
        #expect(end == FeedbackNotes(file: file).length)
    }

    @Test func nothingIsPassedOnTwiceOrInHalf() throws {
        try add(Self.marked)
        let notes = FeedbackNotes(file: file)
        let first = try notes.after(0)
        #expect(first.notes.first?.end == first.end)
        #expect(try notes.after(first.end).notes.isEmpty)
        // Still being written.
        try add(#"{"text":"more","se"#)
        #expect(try notes.after(first.end) == (notes: [], end: first.end))
        try add(#"nd":true}"# + "\n")
        #expect(try notes.after(first.end).notes.map(\.text) == ["more"])
    }

    @Test func aNewFileIsReadFromItsBeginning() throws {
        try add(Self.marked)
        #expect(try FeedbackNotes(file: file).after(1 << 40).notes.count == 1)
        let none = FeedbackNotes(file: file.appendingPathExtension("none"))
        #expect(none.length == 0)
        #expect(try none.after(0).notes.isEmpty)
    }

    /// Tags are words of ours.
    @Test func aVerdictThatIsNoneOfOursIsLeftOut() throws {
        try add(#"{"text":"a","send":true,"lastVerdict":{"status":"acme"}}"# + "\n")
        try add(#"{"text":"b","send":true,"lastVerdict":"no JSON"}"# + "\n")
        #expect(try FeedbackNotes(file: file).after(0).notes.map(\.verdict) == [nil, nil])
    }
}
