import Foundation

/// Parses a single JSONL line into a `ParsedUsageEntry` (or nil if it
/// isn't a billable assistant turn we care about).
///
/// Defensive throughout: malformed JSON, missing fields, unknown types,
/// or `<synthetic>` model all yield nil rather than throwing. ccusage
/// uses the same pattern — a single bad line in a 10MB session
/// transcript must never break the scan, especially since the active
/// session can be mid-write when we read it.
public enum JSONLLineParser {

    /// `<synthetic>` is Claude Code's sentinel for non-billable internal
    /// messages (tool-result processing, compaction, etc). They carry a
    /// `usage` object but Anthropic doesn't bill for them, so we drop
    /// them before any aggregation. ccusage skips these in three places
    /// (data-loader.ts:381, 417, 524); we do it once at parse time.
    public static let syntheticModelSentinel = "<synthetic>"

    // ISO8601DateFormatter parsing is documented thread-safe by Apple,
    // so we mark these `nonisolated(unsafe)` rather than allocating a
    // fresh formatter per line. Hot path: ~hundreds of thousands of
    // lines on full historical scan, allocation cost matters.
    nonisolated(unsafe) private static let timestampDecoder: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter
    }()

    nonisolated(unsafe) private static let timestampDecoderNoFraction: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter
    }()

    /// Hoisted to avoid one `JSONDecoder()` allocation per JSONL line —
    /// on a full historical re-scan that's hundreds of thousands of
    /// fewer allocations. `JSONDecoder` is `Sendable`, so no
    /// `nonisolated(unsafe)` is needed. Settings are left at defaults;
    /// if a future change needs `dateDecodingStrategy` or
    /// `keyDecodingStrategy`, set them inside this initializer (before
    /// any decode call) — never mutate the shared instance from a parse
    /// path.
    private static let decoder = JSONDecoder()

    /// Parse one JSONL line into the billable entries it holds — one per
    /// model call (`usage.iterations`, #218), usually exactly one. Pure, no IO.
    public static func parseAll(
        line: Data,
        aliases: [String: String] = [:],
        rootPath: String? = nil,
        fixedProjectPath: String? = nil,
        fileKind: String? = nil
    ) -> [ParsedUsageEntry] {
        guard !line.isEmpty else { return [] }
        guard let raw = try? decoder.decode(RawJSONLine.self, from: line) else {
            // A complete line that does not decode: real corruption, or a
            // token field whose shape changed. Rare, so one tally add each.
            TelemetryCounters.add("data.malformed_line")
            return []
        }
        guard let entry = entry(from: raw, aliases: aliases, rootPath: rootPath,
                                fixedProjectPath: fixedProjectPath, fileKind: fileKind)
        else { return [] }
        return expand(entry, iterations: raw.message?.usage?.iterations)
    }

    /// The line's archive-only observations (#543), as written. A single-call
    /// `iterations` array names its one call's `type` here, whether or not
    /// that call's token counts decode (the bulk importer reads it the same
    /// way); a split response gets each call's own in `expand`.
    static func observations(from raw: RawJSONLine, fileKind: String?) -> LineObservations {
        let usage = raw.message?.usage
        return LineObservations(.init(
            stopReason: raw.message?.stop_reason,
            serviceTier: usage?.service_tier,
            webSearchRequests: usage?.webSearchRequests,
            webFetchRequests: usage?.webFetchRequests,
            iterationCount: usage?.iterationCount,
            iterationType: usage?.singleIterationType,
            cacheMissReason: raw.message?.cacheMissReason,
            isSidechain: raw.isSidechain,
            agentId: raw.agentId,
            isApiError: raw.isApiErrorMessage,
            requestedModel: raw.requestedModel,
            advisorModel: raw.advisorModel,
            effort: raw.effort,
            perTurnEffort: raw.perTurnEffort,
            promptCacheRequested: raw.promptCacheRequested,
            sessionKind: raw.sessionKind,
            gitBranch: raw.gitBranch,
            attributionAgent: raw.attributionAgent,
            attributionSkill: raw.attributionSkill,
            attributionPlugin: raw.attributionPlugin,
            attributionMcpServer: raw.attributionMcpServer,
            attributionMcpTool: raw.attributionMcpTool,
            fileKind: fileKind))
    }

    /// Parse one JSONL line into its final entry, or nil. Pure function — no
    /// IO. For a multi-iteration response that is the last model call; the
    /// scanner uses `parseAll` and records every one.
    ///
    /// `aliases` is the user-defined project-path remap consulted by
    /// `ProjectPathCanonicalizer.canonicalize(_:aliases:)` after the
    /// worktree-stripping pass. Pass `[:]` (the default) for "no user
    /// aliases" — the worktree-strip behaviour is still applied.
    /// `fixedProjectPath`, when set, is the project the turn is counted as
    /// instead of its `cwd` (`ResolvedRoot.fixedProjectPath`); the raw `cwd`
    /// is still kept as `originalProjectPath`.
    public static func parse(
        line: Data,
        aliases: [String: String] = [:],
        rootPath: String? = nil,
        fixedProjectPath: String? = nil
    ) -> ParsedUsageEntry? {
        parseAll(line: line, aliases: aliases, rootPath: rootPath,
                 fixedProjectPath: fixedProjectPath).last
    }

    public static func parse(
        line: String,
        aliases: [String: String] = [:],
        rootPath: String? = nil,
        fixedProjectPath: String? = nil
    ) -> ParsedUsageEntry? {
        guard let data = line.data(using: .utf8) else { return nil }
        return parse(line: data, aliases: aliases, rootPath: rootPath,
                     fixedProjectPath: fixedProjectPath)
    }

    static func entry(
        from raw: RawJSONLine,
        aliases: [String: String] = [:],
        rootPath: String? = nil,
        fixedProjectPath: String? = nil,
        fileKind: String? = nil
    ) -> ParsedUsageEntry? {
        guard raw.type == "assistant" else { return nil }
        guard let model = raw.message?.model, !model.isEmpty else { return nil }
        if model == syntheticModelSentinel { return nil }

        guard let timestampString = raw.timestamp,
              let timestamp = parseTimestamp(timestampString)
        else { return nil }

        let usage = raw.message?.usage
        let breakdown = breakdown(from: usage)

        // Per ccusage and our own correctness rule: the dedup key requires
        // BOTH messageId and requestId. If either is missing we leave it
        // nil and the dedup pass falls through, accepting the entry. This
        // matches Claude Code's older lines that may lack one or the other.
        let dedupKey: String? = {
            guard let messageId = raw.message?.id, let requestId = raw.requestId else {
                return nil
            }
            return "\(messageId):\(requestId)"
        }()

        return ParsedUsageEntry(
            timestamp: timestamp,
            model: model,
            breakdown: breakdown,
            storedCostUSD: raw.costUSD,
            dedupKey: dedupKey,
            sessionId: raw.sessionId,
            projectPath: (fixedProjectPath ?? raw.cwd)
                .map { ProjectPathCanonicalizer.canonicalize($0, aliases: aliases) },
            // Preserve the raw `cwd` for the sub-path drill-down. Even
            // if the canonical path collapses many subdirs into one
            // git-repo root, the original is still the source of truth
            // about WHERE inside that repo a session ran.
            originalProjectPath: raw.cwd,
            claudeCodeVersion: raw.version,
            rootPath: rootPath,
            entrypoint: raw.entrypoint,
            isApiErrorMessage: raw.isApiErrorMessage ?? false,
            // A finished message carries a stop_reason; a mid-stream
            // snapshot of it doesn't. See `ParsedUsageEntry.isComplete`.
            isComplete: raw.message?.stop_reason != nil,
            speed: usage?.speed,
            inferenceGeo: usage?.inference_geo,
            thinkingTokens: usage?.thinking_tokens,
            observed: observations(from: raw, fileKind: fileKind)
        )
    }

    /// One entry per iteration of a multi-iteration response (#218).
    ///
    /// A response can be more than one model call: a `message` attempt on
    /// one model that falls back to a `fallback_message` on another, say. The
    /// top-level usage describes only the final call — and on a real corpus
    /// mixed its fields, taking `cache_creation`'s split from the first call
    /// and `cache_creation_input_tokens` from the second — so the first
    /// call's tokens silently vanished, on the more expensive model. Each
    /// iteration becomes its own entry, priced on its own model with its own
    /// counts and its own cache-write split.
    ///
    /// The final iteration keeps the line's dedup key; earlier ones get
    /// `<key>#<index>`, so every iteration is unique and every streamed copy
    /// of the same response maps its iterations onto the same keys —
    /// `supersedes` (correctness rule 7) then works per iteration, unchanged.
    /// A single-iteration (or iteration-less) line is returned as is.
    static func expand(
        _ base: ParsedUsageEntry, iterations: [RawJSONLine.RawIteration]?
    ) -> [ParsedUsageEntry] {
        guard let iterations, iterations.count > 1 else { return [base] }
        var out: [ParsedUsageEntry] = []
        for (index, it) in iterations.enumerated() {
            let model = it.model.flatMap { $0.isEmpty ? nil : $0 } ?? base.model
            if model == syntheticModelSentinel { continue }
            let isLast = index == iterations.count - 1
            out.append(ParsedUsageEntry(
                timestamp: base.timestamp,
                model: model,
                breakdown: breakdown(
                    input: it.input_tokens, output: it.output_tokens,
                    cacheRead: it.cache_read_input_tokens,
                    summedCacheCreation: it.cache_creation_input_tokens,
                    split: it.cache_creation),
                // Claude Code's stored cost covers the response as a whole;
                // it stays with the final call rather than being counted twice.
                storedCostUSD: isLast ? base.storedCostUSD : nil,
                dedupKey: base.dedupKey.map { isLast ? $0 : "\($0)#\(index)" },
                sessionId: base.sessionId,
                projectPath: base.projectPath,
                originalProjectPath: base.originalProjectPath,
                claudeCodeVersion: base.claudeCodeVersion,
                rootPath: base.rootPath,
                entrypoint: base.entrypoint,
                isApiErrorMessage: base.isApiErrorMessage,
                isComplete: base.isComplete,
                speed: base.speed,
                inferenceGeo: base.inferenceGeo,
                isIterationPart: true,
                // The top-level usage describes the final call only (see
                // above), so only that call can own its thinking tokens.
                thinkingTokens: isLast ? base.thinkingTokens : nil,
                // Each call's own `type`. The server tool counts are the
                // response's, like its stored cost: the final call carries
                // them, so no sum over the calls counts them twice. The rest
                // describe the line, and every call keeps them.
                observed: base.observed.with {
                    $0.iterationType = it.type
                    if !isLast {
                        $0.webSearchRequests = nil
                        $0.webFetchRequests = nil
                    }
                }))
        }
        return out.isEmpty ? [base] : out
    }

    /// `expand` for an importer holding the iterations as raw JSON (the
    /// DuckDB bulk path), so both ingest paths split responses identically.
    public static func expand(_ base: ParsedUsageEntry, iterationsJSON: String?) -> [ParsedUsageEntry] {
        guard let iterationsJSON, let data = iterationsJSON.data(using: .utf8),
              let list = try? decoder.decode(RawJSONLine.LenientList<RawJSONLine.RawIteration>.self,
                                             from: data)
        else { return [base] }
        return expand(base, iterations: list.items)
    }

    private static func breakdown(from usage: RawJSONLine.RawUsage?) -> TokenBreakdown {
        guard let usage else { return TokenBreakdown() }
        return breakdown(
            input: usage.input_tokens, output: usage.output_tokens,
            cacheRead: usage.cache_read_input_tokens,
            summedCacheCreation: usage.cache_creation_input_tokens,
            split: usage.cache_creation)
    }

    private static func breakdown(
        input: Int64?, output: Int64?, cacheRead: Int64?,
        summedCacheCreation summed: Int64?, split: RawJSONLine.RawCacheCreation?
    ) -> TokenBreakdown {
        // Cache-creation sub-breakdown: prefer the explicit 5m/1h fields
        // when present (Claude Code began emitting them in 2.1.x). Older
        // lines only have the summed `cache_creation_input_tokens` —
        // we treat that as the 5m (cheaper) tier so we never
        // over-estimate cost on legacy data.
        let explicit5m = split?.ephemeral_5m_input_tokens ?? 0
        let explicit1h = split?.ephemeral_1h_input_tokens ?? 0
        let summedCacheCreation = summed ?? 0

        let cc5m: Int64
        let cc1h: Int64
        if explicit5m == 0 && explicit1h == 0 && summedCacheCreation > 0 {
            cc5m = summedCacheCreation
            cc1h = 0
        } else {
            cc5m = explicit5m
            cc1h = explicit1h
        }

        return TokenBreakdown(
            inputTokens: input ?? 0,
            outputTokens: output ?? 0,
            cacheReadTokens: cacheRead ?? 0,
            cacheCreation5mTokens: cc5m,
            cacheCreation1hTokens: cc1h
        )
    }

    private static func parseTimestamp(_ string: String) -> Date? {
        claudeCodeTimestamp(string) ?? parseTimestampWithFormatter(string)
    }

    /// What `parseTimestamp` was before `claudeCodeTimestamp`, and still is
    /// for every other shape: the fractional-seconds formatter, then the plain one.
    static func parseTimestampWithFormatter(_ string: String) -> Date? {
        if let date = timestampDecoder.date(from: string) { return date }
        return timestampDecoderNoFraction.date(from: string)
    }

    /// `2026-03-01T12:00:00.123Z`, the one shape Claude Code writes, read
    /// directly; nil for anything else, which the formatter reads as before.
    ///
    /// `ISO8601DateFormatter.date(from:)` costs about 840,000 instructions a
    /// call. Once the scanner stopped decoding lines that can't be turns, the
    /// timestamps of those that can were 70% of what it spent (25.7 G of
    /// 36.7 G instructions for the 30,629 turns in a 929 MB sample of real
    /// transcripts); this reads the same strings in 0.02 G. The bulk importer
    /// parses every turn's timestamp through here too.
    ///
    /// The `Date` is bit for bit the formatter's: whole milliseconds since 1970
    /// divided by 1,000, as it computes them. Checked against the formatter on
    /// every timestamp of that sample (all of them this shape) and on dates
    /// across the whole range accepted (`ClaudeCodeTimestampTests`, and
    /// `JSONLIngestBench` on any frozen corpus). The range is held to the
    /// years checked, 1970-2199, and to real calendar dates, so an odd one
    /// (`02-30`, a leap second) is never decided here: it goes to the
    /// formatter, whatever it makes of it.
    static func claudeCodeTimestamp(_ string: String) -> Date? {
        claudeCodeMilliseconds(string).map { Date(timeIntervalSince1970: Double($0) / 1000) }
    }

    /// `claudeCodeTimestamp` as whole milliseconds since 1970, exact.
    static func claudeCodeMilliseconds(_ string: String) -> Int64? {
        var string = string
        return string.withUTF8(claudeCodeMilliseconds(utf8:))
    }

    /// The parse itself, a named function rather than the `withUTF8`
    /// closure's body: Xcode 16 type-checks a multi-statement closure together
    /// with the expression around it, and this one timed out (#580).
    private static func claudeCodeMilliseconds(utf8 b: UnsafeBufferPointer<UInt8>) -> Int64? {
        // Typed constants and small guards: one guard of eight
        // `UInt8(ascii:)` comparisons timed out Xcode 16's type checker.
        let dash: UInt8 = 0x2D, colon: UInt8 = 0x3A, tee: UInt8 = 0x54, dot: UInt8 = 0x2E, zed: UInt8 = 0x5A
        guard b.count == 24 else { return nil }
        guard b[4] == dash, b[7] == dash, b[10] == tee else { return nil }
        guard b[13] == colon, b[16] == colon else { return nil }
        guard b[19] == dot, b[23] == zed else { return nil }
        func number(_ from: Int, _ count: Int) -> Int? {
            var value = 0
            for i in from..<(from + count) {
                let digit = Int(b[i]) &- 48
                guard (0...9).contains(digit) else { return nil }
                value = value * 10 + digit
            }
            return value
        }
        guard let year = number(0, 4), let month = number(5, 2), let day = number(8, 2) else { return nil }
        guard let hour = number(11, 2), let minute = number(14, 2), let second = number(17, 2) else { return nil }
        guard let millisecond = number(20, 3) else { return nil }
        guard year >= 1970, year <= 2199, month >= 1, month <= 12 else { return nil }
        let monthDays: Int = daysIn(month: month, year: year)
        guard day >= 1, day <= monthDays else { return nil }
        guard hour < 24, minute < 60, second < 60 else { return nil }
        let days = daysSince1970(year: year, month: month, day: day)
        let totalSeconds: Int = ((days * 24 + hour) * 60 + minute) * 60 + second
        let totalMilliseconds: Int = totalSeconds * 1000 + millisecond
        return Int64(totalMilliseconds)
    }

    /// A timestamp as whole microseconds since 1970, for the transcript
    /// metadata (#275), which the archive stores in microseconds: exact for
    /// the shape Claude Code writes, and the formatter's instant, rounded to
    /// the microsecond, for any other. Going through a `Date` would not be
    /// exact: `Double(ms) / 1000 * 1_000_000` truncates to one microsecond
    /// short for a good share of instants. DuckDB's
    /// `epoch_us(CAST(… AS TIMESTAMPTZ))` reads the same strings to the same
    /// values (`ArchiveImporter.metadataSQL`).
    public static func timestampMicros(_ string: String) -> Int64? {
        if let ms = claudeCodeMilliseconds(string) { return ms * 1000 }
        guard let date = parseTimestampWithFormatter(string) else { return nil }
        return Int64((date.timeIntervalSince1970 * 1_000_000).rounded())
    }

    private static func daysIn(month: Int, year: Int) -> Int {
        switch month {
        case 2: return (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 ? 29 : 28
        case 4, 6, 9, 11: return 30
        default: return 31
        }
    }

    /// Days from 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's
    /// `days_from_civil`).
    private static func daysSince1970(year: Int, month: Int, day: Int) -> Int {
        let y = month <= 2 ? year - 1 : year
        let era = (y >= 0 ? y : y - 399) / 400
        let yearOfEra = y - era * 400
        let dayOfYear = (153 * (month > 2 ? month - 3 : month + 9) + 2) / 5 + day - 1
        let dayOfEra = yearOfEra * 365 + yearOfEra / 4 - yearOfEra / 100 + dayOfYear
        return era * 146_097 + dayOfEra - 719_468
    }

    /// Same timestamp handling for the bulk importer, which gets its fields
    /// from DuckDB rather than from `JSONDecoder` but must interpret them
    /// identically — including the with/without-fractional-seconds fallback.
    /// Exposed rather than duplicated so the two ingest paths can't drift on
    /// something as easy to get subtly wrong as date parsing.
    public static func parseTimestampForImport(_ string: String) -> Date? {
        parseTimestamp(string)
    }
}
