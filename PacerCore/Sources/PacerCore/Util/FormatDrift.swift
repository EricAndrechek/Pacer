import Foundation
import Synchronization

/// "Have we seen this before, on this Mac?" for the format-drift signals: a
/// model id the pricing catalog does not know, a Claude Code version, a
/// `limits[]` kind the usage endpoint never sent before.
///
/// The point of those signals is to learn that Anthropic or Claude Code
/// changed something, once, from the first Mac that meets it. So each value is
/// reported the first time it is seen and then remembered in the app's
/// defaults, capped so a flood of junk cannot grow the store or the quota.
/// The hot path (a value seen already) is one lock and a set
/// lookup; the callers that sit on a per-row path also skip repeats of the
/// previous value before calling in.
public enum FormatDrift {

    /// Remembered values across all kinds. Past this, new values are not
    /// reported at all: a Mac that has met 200 distinct values is not
    /// learning anything new for us.
    public static let capacity = 200

    private static let defaultsKey = "pacer.telemetry.formatDrift"

    /// The remembered set, in memory. Loaded from the store once, then only
    /// written through: the store is never read back to decide. On macOS 15 a
    /// read can return the value from before a write that has just returned,
    /// so a read-modify-write on the store overshot the cap (#572). Keyed by
    /// store instance: the app has exactly one; tests pass a suite each. The
    /// entry holds its store so an instance's address is never reused while
    /// its entry lives.
    private struct Remembered: @unchecked Sendable {
        let store: UserDefaults
        var ordered: [String]
        var set: Set<String>
    }
    private static let remembered = Mutex<[ObjectIdentifier: Remembered]>([:])

    /// True the first time `value` is seen for `kind` on this Mac, and
    /// remembers it. False for a repeat, a value that is not plain
    /// identifier-like text (it would be free text, which never leaves the
    /// Mac), and once the cap is reached.
    @discardableResult
    public static func firstSighting(
        _ kind: String, _ value: String, store: UserDefaults = PacerPreferences.store
    ) -> Bool {
        guard isReportable(value) else { return false }
        let entry = "\(kind)|\(value)"
        let id = ObjectIdentifier(store)
        return remembered.withLock { all in
            var state = all[id] ?? {
                let saved = store.stringArray(forKey: defaultsKey) ?? []
                return Remembered(store: store, ordered: saved, set: Set(saved))
            }()
            guard state.ordered.count < capacity, !state.set.contains(entry) else {
                all[id] = state
                return false
            }
            state.ordered.append(entry)
            state.set.insert(entry)
            all[id] = state
            store.set(state.ordered, forKey: defaultsKey)
            return true
        }
    }

    /// Forget the in-memory set, so the next sighting loads from the store
    /// again (tests only: a new defaults suite is empty but the memory would
    /// still remember; also how a test stands in for a fresh launch).
    static func resetLaunchState() { remembered.withLock { $0.removeAll() } }

    /// Model ids, versions and endpoint kinds are short and made of letters,
    /// digits and `. _ - : + /`. Anything else (spaces, paths with user names,
    /// sentences) is refused.
    static func isReportable(_ value: String) -> Bool {
        guard !value.isEmpty, value.count <= 64 else { return false }
        return value.unicodeScalars.allSatisfy {
            ($0.value < 128 && (CharacterSet.alphanumerics.contains($0) || "._-:+/".unicodeScalars.contains($0)))
        } && !value.contains("..") && !value.hasPrefix("/")
    }

    /// A model id the price ledger has no price for, first sighting only.
    public static func noteUnknownModel(_ model: String) {
        if firstSighting("model", model) {
            Telemetry.count("format.unknown_model", attributes: ["model": .string(model)])
        }
    }

    /// A Claude Code version string read from a transcript line.
    public static func noteClaudeCodeVersion(_ version: String) {
        if firstSighting("cc_version", version) {
            Telemetry.count("format.claude_code_version", attributes: ["version": .string(version)])
        }
    }

    /// A usage-endpoint `limits[]` kind never seen on this Mac.
    public static func noteUsageEndpointKind(_ kind: String) {
        if firstSighting("limits_kind", kind) {
            Telemetry.count("format.usage_endpoint", attributes: ["kind": .string(kind), "change": .string("new_kind")])
        }
    }

    /// Keys of a transcript line's `message.usage` that Pacer reads
    /// (`RawUsage`), plus the ones it knowingly ignores. Anything else is
    /// Claude Code or the API adding a field: a new token class, say, that
    /// would be billed and not counted.
    static let knownUsageKeys: Set<String> = [
        "input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens",
        "cache_creation", "speed", "inference_geo", "iterations", "output_tokens_details",
        "service_tier", "server_tool_use",
    ]

    /// The usage keys on `line` that are not known, as identifier-safe names
    /// (letters, digits, `_`, at most 40 chars). Pure; parses the line once
    /// with `JSONSerialization`, so callers run it on one line per file per
    /// pass, never per line.
    static func unknownUsageKeys(inLine line: Data) -> [String] {
        guard let root = (try? JSONSerialization.jsonObject(with: line)) as? [String: Any],
              let message = root["message"] as? [String: Any],
              let usage = message["usage"] as? [String: Any]
        else { return [] }
        return usage.keys.filter { !knownUsageKeys.contains($0) }.compactMap { key in
            let safe = String(key.lowercased().map { $0.isASCII && ($0.isLetter || $0.isNumber) ? $0 : "_" }.prefix(40))
            return safe.isEmpty ? nil : safe
        }.sorted()
    }

    /// First sighting of each unknown `usage` key on `line` -> `format.usage_field`.
    /// Call on the first usage-bearing line of a file read, not on every line.
    public static func noteUsageFields(inLine line: Data) {
        for key in unknownUsageKeys(inLine: line) where firstSighting("usage_field", key) {
            Telemetry.count("format.usage_field", attributes: ["key": .string(key)])
        }
    }

    /// Latency bucket label used by main-thread stall and click metrics.
    public static func clickBucket(delaySeconds s: Double) -> String {
        switch s * 1000 {
        case ..<50: return "lt50"
        case ..<100: return "50_100"
        case ..<250: return "100_250"
        case ..<1000: return "250_1000"
        default: return "gt1000"
        }
    }
}
