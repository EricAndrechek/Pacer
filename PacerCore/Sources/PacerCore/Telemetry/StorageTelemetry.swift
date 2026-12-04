import Foundation

/// The storage fields of the daily check-in (`storage.*`), every one a band.
///
/// **Why bands, and why strings.** The plan is the shape of the install base
/// (how much Claude Code keeps, how big Pacer's own files get), never one
/// Mac's exact numbers. Each band is a fixed word from the sets below, so
/// nothing a person typed or a disk holds can leave, and no band is narrow
/// enough to single out an install. No path, project or file name is ever
/// read into an attribute.
///
/// **Why it reuses `StorageSnapshot`.** The Storage view's one stat-only walk
/// (`StorageInspector`) already counts, sizes and finds the largest transcript,
/// so the check-in asks that walk and does not make a second one.
public enum StorageTelemetry {

    // MARK: - Bands

    private static let mb: Int64 = 1_048_576
    private static let gb: Int64 = 1_073_741_824

    public static let retentionBands: Set<String> = ["unset", "le30", "31_90", "91_365", "gt365"]
    public static let countBands: Set<String> = ["lt100", "100_1k", "1k_5k", "5k_20k", "gt20k"]
    public static let totalSizeBands: Set<String> = ["lt1gb", "1_5gb", "5_20gb", "20_50gb", "gt50gb"]
    public static let averageSizeBands: Set<String> = ["lt100kb", "100kb_1mb", "1_5mb", "5_20mb", "gt20mb"]
    public static let largestSizeBands: Set<String> = ["lt1mb", "1_10mb", "10_50mb", "50_200mb", "gt200mb"]
    public static let fileSizeBands: Set<String> = ["lt10mb", "10_100mb", "100mb_1gb", "1_5gb", "gt5gb"]
    public static let logsSizeBands: Set<String> = ["lt1mb", "1_10mb", "10_100mb", "100mb_1gb", "gt1gb"]

    /// `nil` is "unset": Claude Code's default (30 days) is in force.
    public static func retentionBand(days: Int?) -> String {
        guard let days else { return "unset" }
        switch days {
        case ..<31: return "le30"
        case ..<91: return "31_90"
        case ..<366: return "91_365"
        default: return "gt365"
        }
    }

    public static func countBand(_ n: Int) -> String {
        switch n {
        case ..<100: "lt100"
        case ..<1_000: "100_1k"
        case ..<5_000: "1k_5k"
        case ..<20_000: "5k_20k"
        default: "gt20k"
        }
    }

    public static func totalSizeBand(bytes: Int64) -> String {
        switch bytes {
        case ..<gb: "lt1gb"
        case ..<(5 * gb): "1_5gb"
        case ..<(20 * gb): "5_20gb"
        case ..<(50 * gb): "20_50gb"
        default: "gt50gb"
        }
    }

    public static func averageSizeBand(bytes: Int64) -> String {
        switch bytes {
        case ..<(100 * 1_024): "lt100kb"
        case ..<mb: "100kb_1mb"
        case ..<(5 * mb): "1_5mb"
        case ..<(20 * mb): "5_20mb"
        default: "gt20mb"
        }
    }

    public static func largestSizeBand(bytes: Int64) -> String {
        switch bytes {
        case ..<mb: "lt1mb"
        case ..<(10 * mb): "1_10mb"
        case ..<(50 * mb): "10_50mb"
        case ..<(200 * mb): "50_200mb"
        default: "gt200mb"
        }
    }

    /// For the database and the raw archive.
    public static func fileSizeBand(bytes: Int64) -> String {
        switch bytes {
        case ..<(10 * mb): "lt10mb"
        case ..<(100 * mb): "10_100mb"
        case ..<gb: "100mb_1gb"
        case ..<(5 * gb): "1_5gb"
        default: "gt5gb"
        }
    }

    public static func logsSizeBand(bytes: Int64) -> String {
        switch bytes {
        case ..<mb: "lt1mb"
        case ..<(10 * mb): "1_10mb"
        case ..<(100 * mb): "10_100mb"
        case ..<gb: "100mb_1gb"
        default: "gt1gb"
        }
    }

    // MARK: - Claude Code's retention setting

    /// `cleanupPeriodDays` from the text of one Claude Code settings file.
    /// nil when the file is not a JSON object, the key is missing, or its
    /// value is not a whole, non-negative number: a malformed value reads as
    /// "unset" rather than guessing what Claude Code would do with it.
    public static func cleanupPeriodDays(settingsJSON: Data) -> Int? {
        guard let object = try? JSONSerialization.jsonObject(with: settingsJSON) as? [String: Any],
              let raw = object["cleanupPeriodDays"] as? NSNumber,
              CFGetTypeID(raw) != CFBooleanGetTypeID() else { return nil }
        let value = raw.doubleValue
        guard value.isFinite, value >= 0 else { return nil }
        return value >= Double(Int32.max) ? Int(Int32.max) : Int(value)
    }

    /// The retention in force under each Claude Code config root: its
    /// `settings.local.json` over its `settings.json` (the order Claude Code
    /// merges them in). Several roots keep the longest, since that is how
    /// long a transcript survives somewhere. Read-only, two small files per
    /// root. Project-level settings are not read: they live in each project's
    /// own folder, which the check-in has no business walking.
    public static func cleanupPeriodDays(configRoots: [URL]) -> Int? {
        var longest: Int?
        for root in configRoots {
            for name in ["settings.local.json", "settings.json"] {
                guard let data = try? Data(contentsOf: root.appendingPathComponent(name), options: .mappedIfSafe),
                      data.count < 1_048_576,
                      let days = cleanupPeriodDays(settingsJSON: data) else { continue }
                longest = max(longest ?? 0, days)
                break
            }
        }
        return longest
    }

    // MARK: - The check-in attributes

    /// Every `storage.*` field. `archiveBytes` is the raw archive with its
    /// write-ahead log; `retentionDays` is nil for unset.
    public static func attributes(snapshot: StorageSnapshot, archiveBytes: Int64?,
                                  retentionDays: Int?) -> Telemetry.Attributes {
        var a: Telemetry.Attributes = [:]
        a["storage.claude_retention_band"] = .string(retentionBand(days: retentionDays))
        let files = snapshot.claudeLogFileCount
        a["storage.transcript_count_band"] = .string(countBand(files))
        a["storage.transcript_size_band"] = .string(totalSizeBand(bytes: snapshot.claudeLogsBytes))
        if files > 0 {
            a["storage.transcript_avg_size_band"] = .string(
                averageSizeBand(bytes: snapshot.claudeLogsBytes / Int64(files)))
            a["storage.transcript_max_size_band"] = .string(
                largestSizeBand(bytes: snapshot.claudeLargestFileBytes))
        }
        a["storage.database_size_band"] = .string(fileSizeBand(bytes: snapshot.pacerDatabaseBytes))
        if let archiveBytes {
            a["storage.archive_size_band"] = .string(fileSizeBand(bytes: archiveBytes))
        }
        a["storage.logs_size_band"] = .string(logsSizeBand(bytes: snapshot.pacerLogsBytes))
        return a
    }
}
