import Foundation

/// How much Claude Code keeps and how large Pacer's files get, as a word of a short list: wide
/// enough that none of them is one Mac's (docs/telemetry-plan.md, "Storage bands"). Counted in
/// 1,024s, as they always were.
public enum StorageBands {
    private static let kb: Int64 = 1_024
    private static let mb = 1_024 * kb
    private static let gb = 1_024 * mb

    public static func transcripts(count: Int) -> String {
        word(Int64(count), [(100, "lt100"), (1_000, "100_1k"), (5_000, "1k_5k"), (20_000, "5k_20k")], else: "gt20k")
    }

    /// Of all transcripts together.
    public static func transcripts(bytes: Int64) -> String {
        word(bytes, [(gb, "lt1gb"), (5 * gb, "1_5gb"), (20 * gb, "5_20gb"), (50 * gb, "20_50gb")], else: "gt50gb")
    }

    /// Of one, on average.
    public static func transcript(bytes: Int64) -> String {
        word(bytes, [(100 * kb, "lt100kb"), (mb, "100kb_1mb"), (5 * mb, "1_5mb"), (20 * mb, "5_20mb")], else: "gt20mb")
    }

    public static func database(bytes: Int64) -> String {
        word(bytes, [(10 * mb, "lt10mb"), (100 * mb, "10_100mb"), (gb, "100mb_1gb"), (5 * gb, "1_5gb")], else: "gt5gb")
    }

    public static func logs(bytes: Int64) -> String {
        word(bytes, [(mb, "lt1mb"), (10 * mb, "1_10mb"), (100 * mb, "10_100mb"), (gb, "100mb_1gb")], else: "gt1gb")
    }

    /// The word of the first limit that `value` is below.
    private static func word(_ value: Int64, _ below: [(limit: Int64, word: String)], else most: String) -> String {
        below.first { value < $0.limit }?.word ?? most
    }
}
