import Foundation

/// A faster way to parse *all* transcripts at once, injected rather than
/// imported.
///
/// The only implementation is DuckDB-backed and lives in the app target,
/// because the widget extension links PacerCore and must never pull in a
/// ~26 MB analytical engine for a chart it renders from rollups. Rather than
/// let that dependency leak downwards, PacerCore states the shape it wants
/// and takes whatever the app hands it — so the widget passes nothing, tests
/// pass a stub, and `ScanCoordinator` keeps exactly one code path either way.
///
/// This is deliberately **not** a replacement for `JSONLScanner`. The scanner
/// is FSEvents-hinted and resumes from per-file byte offsets, so a live cycle
/// touches only the bytes that changed (33-80 ms, ~0% idle CPU). A bulk
/// importer re-reads whole files and only wins when we genuinely want all of
/// them: a first launch, or re-deriving history after a parsing rule changes.
/// Measured on a 1,697-file corpus, that case is 74.8 s through the line
/// parser versus 12.4 s through DuckDB.
public protocol BulkTranscriptImporter: Sendable {
    /// Parse every `*.jsonl` under the roots' `projects/` directories.
    ///
    /// Each entry must carry the `rootPath` the line parser would give it
    /// (`ResolvedRoot.rootPath(forFile:among:)`): it is what separates a pinned
    /// session profile from the default login in `AccountTrail`. And the
    /// project the line parser would give it: a root with a
    /// `fixedProjectPath` (Claude Desktop's agent mode) counts every turn as
    /// that project (`ResolvedRoot.projectPath(forCwd:aliases:)`).
    ///
    /// Implementations must return entries **in ascending timestamp order**
    /// (the rollups' pending-sample lists and the session recomputer both
    /// assume arrival order) and must apply the same acceptance rules as
    /// `JSONLLineParser` — assistant turns only, no `<synthetic>` model,
    /// parseable timestamp, and the legacy summed-cache-creation fallback.
    func importAll(roots: [ClaudePathResolver.ResolvedRoot], aliases: [String: String]) throws -> BulkImportResult
}

public struct BulkImportResult: Sendable {
    /// Accepted entries, ascending by timestamp. May already be deduplicated
    /// by the implementation — `SamplePersister` is idempotent either way.
    public var entries: [ParsedUsageEntry]
    /// What each file looked like when it was read, so the caller can seed
    /// the live scanner's cursors at that point. Without this the very next
    /// cycle re-reads every byte the import just consumed and the whole
    /// exercise saves nothing.
    public var fileMarks: [String: FileMark]
    public var seconds: Double
    /// Transcript metadata the importer read and hands back for the raw
    /// archive (#275). `ArchiveImporter` stages its turn starts and tool
    /// calls on disk for `ArchiveSync` itself (millions of rows on a large
    /// tree, which never need to be Swift values), and returns its agents
    /// here.
    public var metadata: TranscriptMetadata

    public init(entries: [ParsedUsageEntry], fileMarks: [String: FileMark], seconds: Double,
                metadata: TranscriptMetadata = TranscriptMetadata()) {
        self.entries = entries
        self.fileMarks = fileMarks
        self.seconds = seconds
        self.metadata = metadata
    }

    public struct FileMark: Sendable {
        public var size: Int64
        public var mtime: Date

        public init(size: Int64, mtime: Date) {
            self.size = size
            self.mtime = mtime
        }
    }
}
