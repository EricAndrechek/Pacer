import Foundation
import PacerTestSandbox
import Testing
@testable import PacerCore

@Suite("StorageTelemetry")
struct StorageTelemetryTests {
    private let mb: Int64 = 1_048_576
    private let gb: Int64 = 1_073_741_824

    @Test("oldest-transcript age bands, edges, against the injected clock")
    func ageBands() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        func band(_ days: Double) -> String {
            StorageTelemetry.ageBand(oldest: now.addingTimeInterval(-days * 86_400), now: now)
        }
        #expect(StorageTelemetry.ageBand(oldest: nil, now: now) == "none")
        #expect(band(-5) == "lt30d")
        #expect(band(0) == "lt30d")
        #expect(band(29.9) == "lt30d")
        #expect(band(30) == "30_90d")
        #expect(band(89.9) == "30_90d")
        #expect(band(90) == "90_365d")
        #expect(band(364.9) == "90_365d")
        #expect(band(365) == "1_2y")
        #expect(band(729.9) == "1_2y")
        #expect(band(730) == "gt2y")
        #expect(band(5_000) == "gt2y")
    }

    @Test("the walk finds the oldest modification date")
    func oldestFromWalk() throws {
        let fm = FileManager.default
        let dir = TestSandbox.root.appendingPathComponent("storage-age-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: dir) }
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        let old = Date(timeIntervalSince1970: 1_700_000_000)
        for (name, date) in [("a.jsonl", old), ("b.jsonl", old.addingTimeInterval(9_999))] {
            let url = dir.appendingPathComponent(name)
            try Data("x".utf8).write(to: url)
            try fm.setAttributes([.modificationDate: date], ofItemAtPath: url.path)
        }
        let r = StorageInspector.directoryAllocatedSize(dir) { $0.pathExtension == "jsonl" }
        let found = try #require(r.oldest)
        #expect(abs(found.timeIntervalSince(old)) < 1)
        #expect(StorageInspector.directoryAllocatedSize(dir.appendingPathComponent("none")).oldest == nil)
    }

    @Test("StorageTelemetry never opens a settings file")
    func neverReadsSettings() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/PacerCore/Telemetry/StorageTelemetry.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        // Strip comments, which explain why, then look at the code.
        let code = source.split(separator: "\n").filter { !$0.trimmingCharacters(in: .whitespaces).hasPrefix("//") }
            .joined(separator: "\n")
        for forbidden in ["settings.json", "settings.local", "Data(contentsOf", "contentsOfFile", "FileHandle", "JSONSerialization"] {
            #expect(!code.contains(forbidden), "\(forbidden)")
        }
    }

    @Test("count and size band edges")
    func edges() {
        #expect(StorageTelemetry.countBand(99) == "lt100")
        #expect(StorageTelemetry.countBand(100) == "100_1k")
        #expect(StorageTelemetry.countBand(999) == "100_1k")
        #expect(StorageTelemetry.countBand(1_000) == "1k_5k")
        #expect(StorageTelemetry.countBand(5_000) == "5k_20k")
        #expect(StorageTelemetry.countBand(20_000) == "gt20k")
        #expect(StorageTelemetry.totalSizeBand(bytes: gb - 1) == "lt1gb")
        #expect(StorageTelemetry.totalSizeBand(bytes: gb) == "1_5gb")
        #expect(StorageTelemetry.totalSizeBand(bytes: 5 * gb) == "5_20gb")
        #expect(StorageTelemetry.totalSizeBand(bytes: 20 * gb) == "20_50gb")
        #expect(StorageTelemetry.totalSizeBand(bytes: 50 * gb) == "gt50gb")
        #expect(StorageTelemetry.averageSizeBand(bytes: 100 * 1_024 - 1) == "lt100kb")
        #expect(StorageTelemetry.averageSizeBand(bytes: mb) == "1_5mb")
        #expect(StorageTelemetry.averageSizeBand(bytes: 20 * mb) == "gt20mb")
        #expect(StorageTelemetry.largestSizeBand(bytes: mb - 1) == "lt1mb")
        #expect(StorageTelemetry.largestSizeBand(bytes: 10 * mb) == "10_50mb")
        #expect(StorageTelemetry.largestSizeBand(bytes: 200 * mb) == "gt200mb")
        #expect(StorageTelemetry.fileSizeBand(bytes: 0) == "lt10mb")
        #expect(StorageTelemetry.fileSizeBand(bytes: 100 * mb) == "100mb_1gb")
        #expect(StorageTelemetry.fileSizeBand(bytes: 5 * gb) == "gt5gb")
        #expect(StorageTelemetry.logsSizeBand(bytes: mb) == "1_10mb")
        #expect(StorageTelemetry.logsSizeBand(bytes: gb) == "gt1gb")
    }

    @Test("the payload holds only band words, never an exact number")
    func payload() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let snap = StorageSnapshot(pacerDatabaseBytes: 1_234_567_891, pacerLogsBytes: 7_654_321,
                                   claudeLogsBytes: 12_345_678_901, claudeLogFileCount: 3_217,
                                   claudeLargestFileBytes: 87_654_321,
                                   claudeOldestFileDate: now.addingTimeInterval(-123 * 86_400))
        let a = StorageTelemetry.attributes(snapshot: snap, archiveBytes: 4_321_987_654, now: now)
        let expected: [String: String] = [
            "storage.oldest_transcript_age_band": "90_365d",
            "storage.transcript_count_band": "1k_5k",
            "storage.transcript_size_band": "5_20gb",
            "storage.transcript_avg_size_band": "1_5mb",
            "storage.transcript_max_size_band": "50_200mb",
            "storage.database_size_band": "1_5gb",
            "storage.archive_size_band": "1_5gb",
            "storage.logs_size_band": "1_10mb",
        ]
        #expect(a.count == expected.count)
        for (k, v) in expected { #expect(a[k] == .string(v), "\(k)") }
        let allowed = StorageTelemetry.ageBands.union(StorageTelemetry.countBands)
            .union(StorageTelemetry.totalSizeBands).union(StorageTelemetry.averageSizeBands)
            .union(StorageTelemetry.largestSizeBands).union(StorageTelemetry.fileSizeBands)
            .union(StorageTelemetry.logsSizeBands)
        for (_, v) in a {
            guard case .string(let s) = v else { Issue.record("not a string band"); continue }
            #expect(allowed.contains(s))
        }
        // The PostHog event keeps them as they are.
        let event = AnalyticsEvent.dailyCheckin(attributes: a, person: [:], setOnce: [:])
        #expect(event.properties["storage.transcript_count_band"] == .string("1k_5k"))
        #expect(!"\(event.properties)".contains("3217"))
        // No exact date or age leaves.
        let text = "\(event.properties)"
        #expect(!text.contains("123") && !text.contains("1799") && !text.contains("1800000000"))
    }

    @Test("no transcripts: no average or largest; no archive: no archive band")
    func empty() {
        let snap = StorageSnapshot(pacerDatabaseBytes: 0, pacerLogsBytes: 0, claudeLogsBytes: 0, claudeLogFileCount: 0)
        let a = StorageTelemetry.attributes(snapshot: snap, archiveBytes: nil, now: Date(timeIntervalSince1970: 1_800_000_000))
        #expect(a["storage.transcript_avg_size_band"] == nil)
        #expect(a["storage.transcript_max_size_band"] == nil)
        #expect(a["storage.archive_size_band"] == nil)
        #expect(a["storage.oldest_transcript_age_band"] == .string("none"))
        #expect(a["storage.transcript_count_band"] == .string("lt100"))
    }
}
