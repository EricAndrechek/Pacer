import Foundation

/// What somebody said with `pacer feedback`, in `~/.claude/pace/feedback.jsonl`. The program in the
/// app has no address to send anything to. It marks the lines that are to be passed on, those
/// without `--local`, and the app passes their text on and nothing else of them.
public struct FeedbackNotes: Sendable {
    public struct Note: Sendable, Equatable {
        public let text: String
        /// What the last `pacer gate` of that session said: `go`, `paused` or `unknown`.
        public let verdict: String?
        /// Where the line after it begins.
        public let end: UInt64
    }

    let file: URL
    /// What is longer than this was not written by a person in a day.
    private static let most: UInt64 = 1 << 20

    public init(file: URL = URL.homeDirectory.appending(path: ".claude/pace/feedback.jsonl")) {
        self.file = file
    }

    /// How long the file is. 0 when there is none.
    public var length: UInt64 {
        let all = try? FileManager.default.attributesOfItem(atPath: file.path)
        return (all?[.size] as? NSNumber)?.uint64Value ?? 0
    }

    /// The notes after a place that an earlier look ended at. `end` is where the next look begins,
    /// and before a line that is still being written.
    public func after(_ place: UInt64) throws -> (notes: [Note], end: UInt64) {
        let length = length
        // A shorter file is another one.
        var at = place <= length ? place : 0
        guard at < length else { return ([], at) }
        if length - at > Self.most { at = length - Self.most }
        let handle = try FileHandle(forReadingFrom: file)
        defer { try? handle.close() }
        try handle.seek(toOffset: at)
        let text = try handle.readToEnd() ?? Data()
        var notes: [Note] = []
        var rest = text[...]
        while let line = rest.firstIndex(of: UInt8(ascii: "\n")) {
            at += UInt64(line - rest.startIndex + 1)
            if let note = Self.note(rest[..<line], end: at) { notes.append(note) }
            rest = rest[(line + 1)...]
        }
        return (notes, at)
    }

    private static func note(_ line: Data, end: UInt64) -> Note? {
        guard let said = try? JSONSerialization.jsonObject(with: line) as? [String: Any],
              said["send"] as? Bool == true, let text = said["text"] as? String else { return nil }
        let verdict = (said["lastVerdict"] as? [String: Any])?["status"] as? String
        let isKnown = ["go", "paused", "unknown"].contains(verdict)
        return Note(text: text, verdict: isKnown ? verdict : nil, end: end)
    }
}
