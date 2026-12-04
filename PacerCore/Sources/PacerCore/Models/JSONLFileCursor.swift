import Foundation
import SwiftData

/// One byte-offset cursor per JSONL file we've scanned. Lets the scanner
/// resume from where it left off instead of re-parsing the whole file
/// every time FSEvents fires.
///
/// Without cursors a single new line costs an entire file re-parse plus
/// a dedup-set lookup per line — exactly the loop that pegged daemon
/// CPU at 100% before the fix landed (every Claude Code write triggered
/// a ~10s re-scan on a moderately-sized active session).
///
/// `path` is the standardized absolute path of the file (key).
/// `byteOffset` is where the next read should start; equals the file's
/// observed size at the end of the last successful read.
/// `lastSeenMtime` is checked against the file's current mtime so the
/// scanner can fast-skip files that haven't changed (no open, no read).
/// `tailHash` is a hash of the 64 bytes before `byteOffset`, checked before
/// a read resumes there (`TranscriptLineReader`): a file replaced by a
/// longer one with other contents is read again from the start instead of
/// from the middle. Optional, so the column is a plain `ADD COLUMN`, and a
/// row from before it (nil) resumes unchecked.
@Model
public final class JSONLFileCursor {
    @Attribute(.unique) public var path: String
    public var byteOffset: Int64
    public var lastSeenMtime: Date
    public var tailHash: Int64?

    public init(path: String, byteOffset: Int64, lastSeenMtime: Date, tailHash: Int64? = nil) {
        self.path = path
        self.byteOffset = byteOffset
        self.lastSeenMtime = lastSeenMtime
        self.tailHash = tailHash
    }
}
