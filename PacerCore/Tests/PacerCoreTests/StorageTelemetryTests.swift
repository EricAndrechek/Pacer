import Foundation
import Testing
@testable import PacerCore

@Suite("StorageTelemetry")
struct StorageTelemetryTests {
    private let mb: Int64 = 1_048_576
    private let gb: Int64 = 1_073_741_824

    @Test("retention bands, edges")
    func retention() {
        #expect(StorageTelemetry.retentionBand(days: nil) == "unset")
        #expect(StorageTelemetry.retentionBand(days: 0) == "le30")
        #expect(StorageTelemetry.retentionBand(days: 30) == "le30")
        #expect(StorageTelemetry.retentionBand(days: 31) == "31_90")
        #expect(StorageTelemetry.retentionBand(days: 90) == "31_90")
        #expect(StorageTelemetry.retentionBand(days: 91) == "91_365")
        #expect(StorageTelemetry.retentionBand(days: 365) == "91_365")
        #expect(StorageTelemetry.retentionBand(days: 366) == "gt365")
        #expect(StorageTelemetry.retentionBand(days: 99_999) == "gt365")
    }

    @Test("cleanupPeriodDays: unset, a number, malformed")
    func parsing() {
        func days(_ s: String) -> Int? { StorageTelemetry.cleanupPeriodDays(settingsJSON: Data(s.utf8)) }
        #expect(days(#"{"model":"x"}"#) == nil)
        #expect(days(#"{"cleanupPeriodDays": 90}"#) == 90)
        #expect(days(#"{"cleanupPeriodDays": 99999}"#) == 99999)
        #expect(days(#"{"cleanupPeriodDays": "90"}"#) == nil)
        #expect(days(#"{"cleanupPeriodDays": true}"#) == nil)
        #expect(days(#"{"cleanupPeriodDays": -5}"#) == nil)
        #expect(days(#"{"cleanupPeriodDays": null}"#) == nil)
        #expect(days("not json {") == nil)
        #expect(days("[1,2]") == nil)
        #expect(days("") == nil)
    }

    @Test("config roots: local wins over user file; longest root kept; missing is unset")
    func roots() throws {
        let fm = FileManager.default
        let base = fm.temporaryDirectory.appendingPathComponent("storage-tel-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: base) }
        let a = base.appendingPathComponent("a"), b = base.appendingPathComponent("b"), c = base.appendingPathComponent("c")
        for d in [a, b, c] { try fm.createDirectory(at: d, withIntermediateDirectories: true) }
        try Data(#"{"cleanupPeriodDays": 365}"#.utf8).write(to: a.appendingPathComponent("settings.json"))
        try Data(#"{"cleanupPeriodDays": 7}"#.utf8).write(to: a.appendingPathComponent("settings.local.json"))
        #expect(StorageTelemetry.cleanupPeriodDays(configRoots: [a]) == 7)
        try Data(#"{"cleanupPeriodDays": 60}"#.utf8).write(to: b.appendingPathComponent("settings.json"))
        #expect(StorageTelemetry.cleanupPeriodDays(configRoots: [a, b]) == 60)
        #expect(StorageTelemetry.cleanupPeriodDays(configRoots: [c]) == nil)
        #expect(StorageTelemetry.cleanupPeriodDays(configRoots: []) == nil)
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
        let snap = StorageSnapshot(pacerDatabaseBytes: 1_234_567_891, pacerLogsBytes: 7_654_321,
                                   claudeLogsBytes: 12_345_678_901, claudeLogFileCount: 3_217,
                                   claudeLargestFileBytes: 87_654_321)
        let a = StorageTelemetry.attributes(snapshot: snap, archiveBytes: 4_321_987_654, retentionDays: 45)
        let expected: [String: String] = [
            "storage.claude_retention_band": "31_90",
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
        let allowed = StorageTelemetry.retentionBands.union(StorageTelemetry.countBands)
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
    }

    @Test("no transcripts: no average or largest; no archive: no archive band")
    func empty() {
        let snap = StorageSnapshot(pacerDatabaseBytes: 0, pacerLogsBytes: 0, claudeLogsBytes: 0, claudeLogFileCount: 0)
        let a = StorageTelemetry.attributes(snapshot: snap, archiveBytes: nil, retentionDays: nil)
        #expect(a["storage.transcript_avg_size_band"] == nil)
        #expect(a["storage.transcript_max_size_band"] == nil)
        #expect(a["storage.archive_size_band"] == nil)
        #expect(a["storage.claude_retention_band"] == .string("unset"))
        #expect(a["storage.transcript_count_band"] == .string("lt100"))
    }
}
