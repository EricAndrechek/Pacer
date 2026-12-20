import Foundation

/// The store that Pacer kept itself up to 0.9, and that nothing reads any more but `pacer import
/// mac-store`. It stays until the person presses "Free This Space".
///
/// Not the archive beside it, `raw-archive.duckdb`: that one noted more of each request than the
/// store did (why it ended, which tools it used), which the import does not take and which is
/// nowhere else once Claude Code has deleted its transcripts.
public struct OldHistory: Sendable {
    private let folder: URL

    /// The last one is worked out from the store, for the old Pacer alone.
    private static let files = ["pacer.sqlite", "pacer.sqlite-wal", "pacer.sqlite-shm", ".pacer_SUPPORT", "dedup-index.bin"]

    public init(folder: URL) { self.folder = folder }

    /// Nil where macOS gives the app no folder.
    public static var ofThisMac: OldHistory? { AppGroup.folder.map(OldHistory.init(folder:)) }

    /// The file that the import reads.
    public var store: URL { folder.appending(path: Self.files[0]) }
    public var isThere: Bool { FileManager.default.fileExists(atPath: store.path) }

    /// On the disk. Nil when nothing of it is there.
    public func bytes() -> Int64? {
        let there = present
        return there.isEmpty ? nil : there.reduce(0) { $0 + FolderSize.of($1) }
    }

    /// The store goes last: while it is there, the rest is still offered.
    public func delete() throws {
        for file in present.reversed() { try FileManager.default.removeItem(at: file) }
    }

    private var present: [URL] {
        Self.files.map { folder.appending(path: $0) }.filter { FileManager.default.fileExists(atPath: $0.path) }
    }
}
