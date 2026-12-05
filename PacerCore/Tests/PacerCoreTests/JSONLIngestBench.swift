import Darwin
import Foundation
import Testing
@testable import PacerCore

/// The line scanner's read path, stage by stage, on a frozen copy of real
/// transcripts; and the scanner checked against a reference that reads them
/// the way it always has (every byte appended to a line, every line decoded).
///
/// Off unless `PACER_JSONL_BENCH_DIR` names a frozen Claude dir (one holding
/// `projects/`, e.g. `cp -c -R ~/.claude/projects <dir>/`). Run it through
/// `bin/dev-jsonl-bench.sh <dir>`, which builds it in release beside PacerCore:
/// a debug build is 10-50x slower in exactly the loops measured here.
///
/// Each stage prints one `[bench]` line: bytes read, wall time and MB/s (the
/// best of `PACER_JSONL_BENCH_REPS` runs, default 1), the process's CPU time
/// and retired instructions for that run. Files are read once first, so every
/// stage reads from the page cache, as the live scan does: it reads what
/// Claude Code wrote moments ago.
/// Read outside the suite: its trait can't name the suite's own members.
let jsonlIngestBenchDir: URL? = ProcessInfo.processInfo.environment["PACER_JSONL_BENCH_DIR"]
    .flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
let jsonlIngestBenchIsEnabled = jsonlIngestBenchDir != nil

@Suite("JSONL ingest bench", .enabled(if: jsonlIngestBenchIsEnabled), .serialized)
struct JSONLIngestBench {

    static var dir: URL? { jsonlIngestBenchDir }

    static var reps: Int {
        ProcessInfo.processInfo.environment["PACER_JSONL_BENCH_REPS"].flatMap(Int.init) ?? 1
    }

    static var root: ClaudePathResolver.ResolvedRoot {
        let base = dir!
        return ClaudePathResolver.ResolvedRoot(
            root: base, projectsDirectory: base.appendingPathComponent("projects", isDirectory: true))
    }

    // MARK: - The transcripts

    struct Transcript {
        let url: URL
        let path: String
        let size: Int64
        let mtime: Date
    }

    /// Every transcript under the root, as the scanner finds them (hidden
    /// names skipped), in the scanner's order: oldest first.
    static func transcripts(_ root: ClaudePathResolver.ResolvedRoot) -> [Transcript] {
        let keys: Set<URLResourceKey> = [.isRegularFileKey, .contentModificationDateKey, .fileSizeKey]
        guard let walk = FileManager.default.enumerator(
            at: root.projectsDirectory, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles])
        else { return [] }
        var out: [Transcript] = []
        while let next = walk.nextObject() as? URL {
            guard next.pathExtension == "jsonl",
                  let values = try? next.resourceValues(forKeys: keys), values.isRegularFile == true,
                  let mtime = values.contentModificationDate, let size = values.fileSize
            else { continue }
            let url = next.standardizedFileURL
            out.append(Transcript(url: url, path: url.path, size: Int64(size), mtime: mtime))
        }
        return out.sorted { $0.mtime < $1.mtime }
    }

    // MARK: - The reference: the read path as it was

    /// The scanner's read loop before the fast path, verbatim: 64 KB reads,
    /// each byte appended to the line being built, each line copied out. Calls
    /// `line` with each complete non-empty line; returns the bytes consumed
    /// (through the last newline).
    static func legacyLines(of url: URL, from offset: Int64 = 0, _ line: (Data) -> Void) throws -> Int64 {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        if offset > 0 { try handle.seek(toOffset: UInt64(offset)) }
        var pending: [UInt8] = []
        var consumed: Int64 = 0
        while try autoreleasepool(invoking: { () throws -> Bool in
            guard let chunk = try handle.read(upToCount: 64 * 1024), !chunk.isEmpty else { return false }
            for byte in chunk {
                if byte == 0x0A {
                    if !pending.isEmpty { line(Data(pending)) }
                    consumed += Int64(pending.count + 1)
                    pending.removeAll(keepingCapacity: true)
                } else {
                    pending.append(byte)
                }
            }
            return true
        }) {}
        return consumed
    }

    struct Reference {
        var entries: [ParsedUsageEntry] = []
        var parsed = 0
        var repeats = 0
        var offsets: [String: Int64] = [:]
    }

    /// A whole scan the way the scanner did it before the fast path: every
    /// line of every file decoded, the copies reduced by `CopySelection`.
    static func referenceScan(_ root: ClaudePathResolver.ResolvedRoot) throws -> Reference {
        var kept = CopySelection()
        var ref = Reference()
        for file in transcripts(root) {
            let fileKind = root.fileKind(forFile: file.path)
            ref.offsets[file.path] = try legacyLines(of: file.url) { line in
                for entry in JSONLLineParser.parseAll(
                    line: line, rootPath: root.root.path, fixedProjectPath: root.fixedProjectPath,
                    fileKind: fileKind
                ) {
                    ref.parsed += 1
                    kept.offer(entry, from: file.path)
                }
            }
        }
        ref.repeats = kept.repeats
        ref.entries = kept.entries
        return ref
    }

    // MARK: - Measuring

    struct Sample {
        let wall: UInt64
        let cpu: Double
        let instructions: UInt64
    }

    static func now() -> Sample {
        var usage = rusage()
        getrusage(RUSAGE_SELF, &usage)
        let cpu = Double(usage.ru_utime.tv_sec + usage.ru_stime.tv_sec)
            + Double(usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) / 1e6
        var info = rusage_info_v4()
        let ok = withUnsafeMutablePointer(to: &info) { ptr in
            ptr.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(getpid(), RUSAGE_INFO_V4, $0)
            }
        } == 0
        return Sample(wall: DispatchTime.now().uptimeNanoseconds, cpu: cpu,
                      instructions: ok ? info.ri_instructions : 0)
    }

    /// Runs `body` `reps` times and prints its best run.
    static func stage(_ name: String, bytes: Int64, _ body: () throws -> Int) rethrows {
        var best: (wall: Double, cpu: Double, instructions: UInt64, result: Int)?
        for _ in 0..<reps {
            let a = now()
            let result = try body()
            let b = now()
            let run = (wall: Double(b.wall - a.wall) / 1e9, cpu: b.cpu - a.cpu,
                       instructions: b.instructions - a.instructions, result: result)
            if best == nil || run.wall < best!.wall { best = run }
        }
        report(name, bytes: bytes, best!)
    }

    static func stageAsync(_ name: String, bytes: Int64, _ body: () async throws -> Int) async rethrows {
        var best: (wall: Double, cpu: Double, instructions: UInt64, result: Int)?
        for _ in 0..<reps {
            let a = now()
            let result = try await body()
            let b = now()
            let run = (wall: Double(b.wall - a.wall) / 1e9, cpu: b.cpu - a.cpu,
                       instructions: b.instructions - a.instructions, result: result)
            if best == nil || run.wall < best!.wall { best = run }
        }
        report(name, bytes: bytes, best!)
    }

    static func report(_ name: String, bytes: Int64,
                       _ run: (wall: Double, cpu: Double, instructions: UInt64, result: Int)) {
        let mb = Double(bytes) / 1e6
        print(String(format: "[bench] %-26@ %8.1f MB %8.3f s %8.0f MB/s  cpu %7.3f s  instr %7.2f G  (%d)",
                     name as NSString, mb, run.wall, mb / run.wall, run.cpu,
                     Double(run.instructions) / 1e9, run.result))
    }

    // MARK: - Stages

    @Test func stages() async throws {
        setvbuf(stdout, nil, _IOLBF, 0)
        let root = Self.root
        let files = Self.transcripts(root)
        let bytes = files.reduce(Int64(0)) { $0 + $1.size }
        print("[bench] \(files.count) transcripts, \(String(format: "%.1f", Double(bytes) / 1e6)) MB, reps \(Self.reps)")

        // Into the page cache, and the floor: reading alone.
        try Self.stage("read (1 MB chunks)", bytes: bytes) {
            var total = 0
            for file in files {
                let handle = try FileHandle(forReadingFrom: file.url)
                defer { try? handle.close() }
                while let chunk = try handle.read(upToCount: 1 << 20), !chunk.isEmpty { total += chunk.count }
            }
            return total
        }

        try Self.stage("old: split", bytes: bytes) {
            var lines = 0
            for file in files { _ = try Self.legacyLines(of: file.url) { _ in lines += 1 } }
            return lines
        }
        try Self.stage("old: split + decode", bytes: bytes) {
            var entries = 0
            for file in files {
                _ = try Self.legacyLines(of: file.url) { line in
                    entries += JSONLLineParser.parseAll(line: line).count
                }
            }
            return entries
        }
        try Self.stage("old: scan (reference)", bytes: bytes) {
            try Self.referenceScan(root).entries.count
        }

        try Self.stage("new: split", bytes: bytes) {
            var lines = 0
            for file in files { _ = try TranscriptLineReader.read(file.url, from: 0) { _ in lines += 1 } }
            return lines
        }
        try Self.stage("new: split + decode", bytes: bytes) {
            var entries = 0
            for file in files {
                _ = try TranscriptLineReader.read(file.url, from: 0) { line in
                    entries += JSONLLineParser.parseAll(line: Data(bytes: line.baseAddress!, count: line.count)).count
                }
            }
            return entries
        }
        try Self.stage("new: filter", bytes: bytes) {
            var lines = 0
            for file in files {
                _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnCandidates) { _ in lines += 1 }
            }
            return lines
        }
        let decoder = JSONDecoder()
        var stamps: [String] = []
        for file in files {
            _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnCandidates) { line in
                if let stamp = (try? decoder.decode(RawJSONLine.self, from: Data(bytes: line.baseAddress!, count: line.count)))?.timestamp {
                    stamps.append(stamp)
                }
            }
        }
        try Self.stage("timestamps: formatter", bytes: bytes) {
            stamps.reduce(0) { $0 + (JSONLLineParser.parseTimestampWithFormatter($1) == nil ? 0 : 1) }
        }
        try Self.stage("timestamps: direct", bytes: bytes) {
            stamps.reduce(0) { $0 + (JSONLLineParser.parseTimestampForImport($1) == nil ? 0 : 1) }
        }
        try Self.stage("new: filter + decode", bytes: bytes) {
            var entries = 0
            for file in files {
                _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnCandidates) { line in
                    entries += JSONLLineParser.parseAll(line: Data(bytes: line.baseAddress!, count: line.count)).count
                }
            }
            return entries
        }
        try await Self.stageAsync("scanner: scan", bytes: bytes) {
            try await JSONLScanner().scan(roots: [root]) { (_: ParsedUsageEntry) in }.progress.entriesAccepted
        }

        // The transcript metadata (#275): the user records join the filter's
        // pass, and every candidate line is walked for its rows.
        try Self.stage("meta: filter + user", bytes: bytes) {
            var lines = 0
            for file in files {
                _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnAndUserCandidates) { _, _ in
                    lines += 1
                }
            }
            return lines
        }
        try Self.stage("meta: filter + extract", bytes: bytes) {
            var rows = 0
            for file in files {
                _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnAndUserCandidates) { line, _ in
                    let found = TranscriptMetadataExtractor.rows(in: line, fileKind: "main")
                    rows += (found.turnStart == nil ? 0 : 1) + found.toolUses.count + found.toolResults.count
                }
            }
            return rows
        }
        try await Self.stageAsync("scanner: scan + metadata", bytes: bytes) {
            try await JSONLScanner().scan(roots: [root], collectMetadata: true) { (_: ParsedUsageEntry) in }
                .metadata.count
        }
    }

    // MARK: - Differential

    /// Every line of every file, through the old split: a line the filter
    /// skips must be one the decoder makes nothing of. This is the proof that
    /// skipping lost nothing, line by line, beside the scan-level check below.
    @Test func everySkippedLineMakesNoEntry() throws {
        let files = Self.transcripts(Self.root)
        var lines = 0, kept = 0, keptBytes = 0, allBytes = 0, entryLines = 0, lost = 0
        for file in files {
            _ = try Self.legacyLines(of: file.url) { line in
                lines += 1
                allBytes += line.count
                let entries = JSONLLineParser.parseAll(line: line)
                if !entries.isEmpty { entryLines += 1 }
                if line.withUnsafeBytes(TurnLineFilter.mayHoldTurn) {
                    kept += 1
                    keptBytes += line.count
                } else if !entries.isEmpty {
                    lost += 1
                }
            }
        }
        print("[diff] filter: kept \(kept) of \(lines) lines, \(keptBytes / 1_000_000) of \(allBytes / 1_000_000) MB; "
              + "lines with entries \(entryLines), of them skipped \(lost)")
        #expect(lost == 0)
    }

    /// Every timestamp on every line that can be a turn: read directly where
    /// it has Claude Code's shape, it is the formatter's `Date` to the bit.
    @Test func everyTimestampReadsAsTheFormatterReadsIt() throws {
        var stamps = 0, direct = 0, differ = 0
        for file in Self.transcripts(Self.root) {
            _ = try TranscriptLineReader.read(file.url, from: 0, lines: .turnCandidates) { line in
                guard let raw = try? JSONDecoder().decode(
                    RawJSONLine.self, from: Data(bytes: line.baseAddress!, count: line.count)),
                      let stamp = raw.timestamp else { return }
                stamps += 1
                guard let read = JSONLLineParser.claudeCodeTimestamp(stamp) else { return }
                direct += 1
                let formatter = JSONLLineParser.parseTimestampWithFormatter(stamp)
                if read.timeIntervalSinceReferenceDate.bitPattern
                    != formatter?.timeIntervalSinceReferenceDate.bitPattern { differ += 1 }
            }
        }
        print("[diff] timestamps: \(stamps), read directly \(direct), differing from the formatter \(differ)")
        #expect(differ == 0)
    }

    /// The scanner against the reference: the same entries, every field (the
    /// tokens, the attribution and every archive observation, #543:
    /// `ParsedUsageEntry` is Equatable over all of them), the same counts and
    /// the same cursor for every file.
    @Test func scannerMatchesTheReference() async throws {
        let root = Self.root
        let reference = try Self.referenceScan(root)
        final class Box: @unchecked Sendable { var entries: [ParsedUsageEntry] = [] }
        let box = Box()
        let result = try await JSONLScanner().scan(roots: [root]) { (entry: ParsedUsageEntry) in
            box.entries.append(entry)
        }

        #expect(result.progress.entriesParsed == reference.parsed)
        #expect(result.progress.entriesAccepted == reference.entries.count)
        #expect(result.progress.duplicatesDropped == reference.repeats)
        // Every field of every entry (`ParsedUsageEntry` is Equatable over all
        // of them), as multisets: the order is first appearance, which follows
        // file order, and files that share an mtime may sort either way.
        let mine = Dictionary(box.entries.map { ($0, 1) }, uniquingKeysWith: +)
        let theirs = Dictionary(reference.entries.map { ($0, 1) }, uniquingKeysWith: +)
        #expect(mine == theirs)
        #expect(result.updatedCursors.mapValues(\.byteOffset) == reference.offsets)

        func sum(_ e: [ParsedUsageEntry], _ f: (TokenBreakdown) -> Int64) -> Int64 {
            e.reduce(0) { $0 + f($1.breakdown) }
        }
        let thinking = box.entries.reduce(0) { $0 + ($1.thinkingTokens ?? 0) }
        print("[diff] entries=\(box.entries.count) parsed=\(result.progress.entriesParsed) "
              + "repeats=\(result.progress.duplicatesDropped) "
              + "input=\(sum(box.entries, \.inputTokens)) output=\(sum(box.entries, \.outputTokens)) "
              + "cacheRead=\(sum(box.entries, \.cacheReadTokens)) cc5m=\(sum(box.entries, \.cacheCreation5mTokens)) "
              + "cc1h=\(sum(box.entries, \.cacheCreation1hTokens)) thinking=\(thinking) "
              + "files=\(result.updatedCursors.count) match=\(mine == theirs)")
    }
}
