import Foundation

/// Walks a Claude Code `projects/` directory tree, streams every
/// `*.jsonl` file from a per-file byte-offset cursor, and emits parsed
/// entries with cross-file deduplication applied.
///
/// **Why per-file cursors:** Claude Code writes JSONL line-by-line while
/// a session is active. Without offset tracking, every FSEvents trigger
/// re-parses the whole active file (hundreds of lines, thousands of
/// dedup-set lookups), which would peg the daemon at 100% CPU during
/// any active coding session. Cursors make a "one new line arrived"
/// scan touch ~one line.
///
/// The cursor is `(byteOffset, lastSeenMtime)`. A file is fast-skipped
/// (no open, no read) when both match the live values. Files past
/// their cursor get opened and read from the saved offset to EOF; the
/// new offset persists for the next scan. Truncation (file shorter
/// than cursor.byteOffset) resets the cursor to 0 — a deliberately
/// rare path; JSONL writes are append-only.
public actor JSONLScanner {

    /// One file's resume state. Caller (ScanCoordinator) loads the
    /// known cursors before each scan and persists the updated set
    /// afterwards. Storage lives in the SwiftData store as
    /// `JSONLFileCursor` rows.
    public struct CursorState: Sendable, Equatable {
        public var byteOffset: Int64
        public var lastSeenMtime: Date

        public init(byteOffset: Int64, lastSeenMtime: Date) {
            self.byteOffset = byteOffset
            self.lastSeenMtime = lastSeenMtime
        }
    }

    public struct ScanProgress: Sendable {
        public let filesScanned: Int
        public let filesSkipped: Int
        public let entriesParsed: Int
        public let entriesAccepted: Int
        public let duplicatesDropped: Int
    }

    public struct ScanResult: Sendable {
        public let progress: ScanProgress
        /// Updated cursors for files that were actually opened this
        /// scan. Files that were fast-skipped are NOT in this dict —
        /// their existing cursor is still authoritative.
        public let updatedCursors: [String: CursorState]
        /// The transcript metadata the scan read (#275), one row per identity
        /// (`TranscriptMetadataSelection`); empty unless it was asked to
        /// collect it.
        public var metadata = TranscriptMetadata()
    }

    private struct Candidate {
        let url: URL
        let path: String
        let size: Int64
        let mtime: Date
        let cursor: CursorState?
        /// The data root this file was enumerated under, or nil for the
        /// default `~/.claude`. Attribution needs it: with two accounts
        /// running at once, the profile directory a turn was written to is
        /// the only thing that separates them.
        let rootPath: String?
        /// The root's fixed project, if it has one (`ResolvedRoot`).
        let fixedProjectPath: String?
        /// The root itself, for the file's kind (#222), worked out only when
        /// the file is opened.
        let root: ClaudePathResolver.ResolvedRoot?
    }

    /// Each subagent meta file read, by path, as it was when read: read
    /// again only once it changes (#275).
    private var agentMetaSeen: [String: FileStamp] = [:]

    private struct FileStamp: Equatable {
        let size: Int64
        let seconds: Int
        let nanoseconds: Int
    }

    public init() {}

    /// Scan one or more roots, streaming new `ParsedUsageEntry` values
    /// to the caller. The caller passes in the known cursors and is
    /// responsible for persisting the returned `updatedCursors`.
    ///
    /// `aliases` is the user-defined project-path remap applied at
    /// parse time. The default `[:]` keeps the worktree-stripping
    /// canonicalization but applies no user remaps — fine for tests
    /// and for any caller that hasn't loaded aliases yet.
    ///
    /// `hintedPaths`, when non-nil and non-empty, restricts the
    /// candidate set to **only** those paths instead of walking the
    /// roots' `FileManager.enumerator`. ScanCoordinator hands this in
    /// after consuming the JSONLWatcher's FSEvents-reported paths,
    /// which is what makes the steady-state scan O(#changed-files)
    /// instead of O(#JSONL-files-known). When `nil` or empty (manual
    /// triggers, backstop ticks, the first-scan-after-startup before
    /// any FSEvent has fired), falls back to the full walk so we never
    /// miss a file FSEvents didn't tell us about.
    /// Async-emit overload kept for tests that aggregate via an actor
    /// (`DateCollector`, `CostCollector`, etc. in CCusageGroundTruthTests).
    /// Delegates to the sync-emit primary form using a per-entry
    /// `await` shim. Slower than the sync form by exactly one actor
    /// hop per emit — fine for tests and ground-truth tooling, but
    /// **do not use from the production ScanCoordinator path**: see
    /// `InsertSink` for the buffer-then-flush pattern that avoids
    /// the per-entry MainActor hop entirely.
    public func scan(
        roots: [ClaudePathResolver.ResolvedRoot],
        cursors: [String: CursorState] = [:],
        aliases: [String: String] = [:],
        hintedPaths: Set<String>? = nil,
        collectMetadata: Bool = false,
        emit: @Sendable (ParsedUsageEntry) async -> Void
    ) async throws -> ScanResult {
        // Buffer entries synchronously into a Sendable box, then
        // drain in one async pass after scan completes — preserves
        // test ordering without re-introducing per-entry suspensions
        // inside the scanner. The box is necessary because the
        // sync-emit closure crosses a `@Sendable` boundary and Swift
        // can't see through a captured `var` for concurrency
        // analysis.
        final class Box: @unchecked Sendable {
            var entries: [ParsedUsageEntry] = []
        }
        let box = Box()
        let result = try await scan(
            roots: roots,
            cursors: cursors,
            aliases: aliases,
            hintedPaths: hintedPaths,
            collectMetadata: collectMetadata,
            emit: { entry in box.entries.append(entry) }
        )
        for entry in box.entries { await emit(entry) }
        return result
    }

    public func scan(
        roots: [ClaudePathResolver.ResolvedRoot],
        cursors: [String: CursorState] = [:],
        aliases: [String: String] = [:],
        hintedPaths: Set<String>? = nil,
        collectMetadata: Bool = false,
        emit: @Sendable (ParsedUsageEntry) -> Void
    ) async throws -> ScanResult {
        let candidates: [Candidate]
        if let hintedPaths, !hintedPaths.isEmpty {
            candidates = collectHintedCandidates(
                hintedPaths: hintedPaths, roots: roots, cursors: cursors)
        } else {
            candidates = collectCandidates(roots: roots, cursors: cursors)
        }
        // Sort by mtime ascending: older files first, so entries go out in
        // roughly the order their turns happened. Which copy of a message
        // is kept does NOT depend on this order — see `CopySelection`.
        let sorted = candidates.sorted { $0.mtime < $1.mtime }

        // One copy per dedup key, decided by `ParsedUsageEntry.isKept` over
        // every copy this scan reads, and emitted once, after the last file.
        // A streamed message lands in the transcript several times and only
        // the last copy carries the real output (correctness rule 7), so the
        // kept copy is not the first one seen; and emitting each improvement
        // as it arrived, as this used to, had the persister insert a new
        // message's mid-stream copy and then upgrade it in the same pass —
        // the finished tokens on the partial copy's timestamp, where the bulk
        // importer, reading the same lines, inserted the finished copy (#334).
        // Copies split across scans still reach the persister as an upgrade;
        // that is the persister's job.
        var kept = CopySelection()
        // The transcript metadata (#275), when asked for: user records and
        // tool calls, one row per identity by the bulk importer's rule.
        var metadata = TranscriptMetadataSelection()
        // Only the turn candidates are read unless it is: the user records
        // are a sixth of a real tree's bytes, mostly tool results.
        let lines: TranscriptLineReader.Lines = collectMetadata ? .turnAndUserCandidates : .turnCandidates
        var filesScanned = 0
        var filesSkipped = 0
        var entriesParsed = 0
        var updatedCursors: [String: CursorState] = [:]

        for c in sorted {
            // Fast-skip: nothing changed since last scan.
            if let cur = c.cursor,
               cur.byteOffset == c.size,
               cur.lastSeenMtime == c.mtime {
                filesSkipped += 1
                continue
            }

            // Determine starting offset. Truncation (file smaller than
            // saved cursor) → reset to 0. Otherwise resume from cursor,
            // or 0 for a brand-new file.
            let startOffset: Int64 = {
                if let cur = c.cursor, cur.byteOffset <= c.size {
                    return cur.byteOffset
                }
                // A file that shrank under its cursor (rewritten or compacted).
                if c.cursor != nil { TelemetryCounters.add("data.cursor_reset") }
                return 0
            }()

            filesScanned += 1
            do {
                // Drift check on the first usage-bearing line of this read
                // only: one extra JSON parse per file per pass, not per line.
                var checkedUsageFields = false
                let fileKind = c.root?.fileKind(forFile: c.path)
                // Only lines that can be a turn are decoded (`TurnLineFilter`):
                // 85% of a real tree's bytes are request logs, tool results and
                // attachments, which the decoder parsed in full to throw away.
                let bytesConsumed = try TranscriptLineReader.read(
                    c.url, from: startOffset, lines: lines
                ) { line, isTurn in
                    if collectMetadata {
                        let rows = TranscriptMetadataExtractor.rows(in: line, fileKind: fileKind)
                        if !rows.isEmpty { metadata.offer(rows, from: c.path) }
                    }
                    guard isTurn else { return }
                    let lineData = Data(bytes: line.baseAddress!, count: line.count)
                    // Usually one entry; one per model call when the response
                    // fell back to another model (#218).
                    for entry in JSONLLineParser.parseAll(
                        line: lineData, aliases: aliases, rootPath: c.rootPath,
                        fixedProjectPath: c.fixedProjectPath, fileKind: fileKind
                    ) {
                        entriesParsed += 1
                        kept.offer(entry, from: c.path)
                        if !checkedUsageFields {
                            checkedUsageFields = true
                            FormatDrift.noteUsageFields(inLine: lineData)
                        }
                    }
                }

                if collectMetadata, let agent = agentMeta(forTranscript: c.path, fileKind: fileKind) {
                    metadata.offer(agent)
                }

                // Cursor advances only by complete lines we consumed.
                // A trailing partial write (line started, no newline yet)
                // is left in the file; the next scan picks it up.
                let newOffset = startOffset + bytesConsumed
                updatedCursors[c.path] = CursorState(
                    byteOffset: newOffset,
                    lastSeenMtime: c.mtime
                )
            } catch {
                // Per ccusage: a single unreadable file shouldn't poison
                // the scan. Don't update its cursor — next scan retries.
                Log.write("JSONLScanner", "skipping \(c.url.lastPathComponent): \(error)")
                continue
            }
        }

        for entry in kept.entries { emit(entry) }

        return ScanResult(
            progress: ScanProgress(
                filesScanned: filesScanned,
                filesSkipped: filesSkipped,
                entriesParsed: entriesParsed,
                entriesAccepted: kept.entries.count,
                duplicatesDropped: kept.repeats
            ),
            updatedCursors: updatedCursors,
            metadata: metadata.metadata
        )
    }

    /// The agent row in the meta file beside a subagent or workflow
    /// transcript this scan opened, when the file is new to this scanner or
    /// has changed since it was read: one `stat` per opened transcript, a
    /// read only when it moved. The archive keeps one row per distinct
    /// content, so a meta read again after a relaunch adds nothing.
    private func agentMeta(forTranscript path: String, fileKind: String?) -> AgentRow? {
        guard fileKind == "subagent" || fileKind == "workflow",
              let meta = AgentMetaReader.metaPath(forTranscript: path)
        else { return nil }
        var info = stat()
        guard stat(meta, &info) == 0 else { return nil }
        let stamp = FileStamp(size: Int64(info.st_size), seconds: info.st_mtimespec.tv_sec,
                              nanoseconds: info.st_mtimespec.tv_nsec)
        guard agentMetaSeen[meta] != stamp,
              let row = AgentMetaReader.row(forTranscript: path, fileKind: fileKind)
        else { return nil }
        agentMetaSeen[meta] = stamp
        return row
    }

    // MARK: - Internal

    /// Build candidates from a pre-known set of paths (FSEvents hints).
    /// Skips the recursive directory enumeration entirely — just stats
    /// each hinted path and rejects ones that don't exist (a file may
    /// be deleted between FSEvent and scan) or aren't regular `.jsonl`
    /// files. Per-file stat is the same `URL.resourceValues` call the
    /// walk variant uses, so cursor semantics stay identical.
    ///
    /// Each hinted file is matched back to the root it sits under, the same
    /// join the bulk importer makes (`ResolvedRoot.root(forFile:among:)`).
    /// It used to be stamped with no root at all, which reads as the default
    /// login: right for `~/.claude`, and wrong for every live turn of a pinned
    /// profile or an agent-mode session, whose root is what names its
    /// account. A file no root claims keeps that old nil, so a `~/.claude`
    /// that is a symlink (FSEvents reports the resolved path) still scans.
    nonisolated private func collectHintedCandidates(
        hintedPaths: Set<String>,
        roots: [ClaudePathResolver.ResolvedRoot],
        cursors: [String: CursorState]
    ) -> [Candidate] {
        // The same roots by their resolved paths, for a hint that arrived in
        // that form. Built once per call; there are a handful of roots.
        let resolvedRoots = roots.map {
            ClaudePathResolver.ResolvedRoot(
                root: $0.root, projectsDirectory: $0.projectsDirectory.resolvingSymlinksInPath(),
                fixedProjectPath: $0.fixedProjectPath)
        }
        var out: [Candidate] = []
        out.reserveCapacity(hintedPaths.count)
        let resourceKeys: Set<URLResourceKey> = [
            .isRegularFileKey,
            .contentModificationDateKey,
            .fileSizeKey,
        ]
        for raw in hintedPaths {
            // Only consider `.jsonl` — JSONLWatcher should have
            // pre-filtered, but defense-in-depth in case a caller
            // hands us something else.
            guard raw.hasSuffix(".jsonl") else { continue }
            let url = URL(fileURLWithPath: raw).standardizedFileURL
            guard let values = try? url.resourceValues(forKeys: resourceKeys),
                  values.isRegularFile == true,
                  let mtime = values.contentModificationDate,
                  let size = values.fileSize
            else { continue }
            let path = url.path
            let root = ClaudePathResolver.ResolvedRoot.root(forFile: path, among: roots)
                ?? ClaudePathResolver.ResolvedRoot.root(forFile: path, among: resolvedRoots)
            out.append(Candidate(
                url: url,
                path: path,
                size: Int64(size),
                mtime: mtime,
                cursor: cursors[path],
                rootPath: root?.root.path,
                fixedProjectPath: root?.fixedProjectPath,
                root: root
            ))
        }
        return out
    }

    nonisolated private func collectCandidates(
        roots: [ClaudePathResolver.ResolvedRoot],
        cursors: [String: CursorState]
    ) -> [Candidate] {
        let fm = FileManager.default
        var seenPaths = Set<String>()
        var out: [Candidate] = []
        let resourceKeys: Set<URLResourceKey> = [
            .isRegularFileKey,
            .contentModificationDateKey,
            .fileSizeKey,
        ]

        for root in roots {
            guard let enumerator = fm.enumerator(
                at: root.projectsDirectory,
                includingPropertiesForKeys: Array(resourceKeys),
                options: [.skipsHiddenFiles]
            ) else { continue }

            while let next = enumerator.nextObject() as? URL {
                guard next.pathExtension == "jsonl" else { continue }
                guard let values = try? next.resourceValues(forKeys: resourceKeys),
                      values.isRegularFile == true,
                      let mtime = values.contentModificationDate,
                      let size = values.fileSize
                else { continue }

                let standardized = next.standardizedFileURL
                let path = standardized.path
                guard !seenPaths.contains(path) else { continue }
                seenPaths.insert(path)

                out.append(Candidate(
                    url: standardized,
                    path: path,
                    size: Int64(size),
                    mtime: mtime,
                    cursor: cursors[path],
                    // The config root, not the projects dir — that is what
                    // an activation is keyed on. The default `~/.claude`
                    // is passed through as itself rather than special-cased
                    // to nil: `AccountTrail` falls back to the default-login
                    // spans for any root no activation has claimed, so the
                    // ordinary case needs no branch here.
                    rootPath: root.root.path,
                    fixedProjectPath: root.fixedProjectPath,
                    root: root
                ))
            }
        }
        return out
    }
}
