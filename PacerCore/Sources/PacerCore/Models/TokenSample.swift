import Foundation
import SwiftData

/// One billable assistant turn observed in a Claude Code JSONL transcript.
/// Append-only: the scan layer enforces dedup against `dedupKey` before
/// inserting (we keep an in-memory Set populated at scan startup) so the
/// table grows by exactly one row per real turn even across re-scans of
/// the same files.
///
/// Why no `@Attribute(.unique)` on `dedupKey`: many entries lack
/// `messageId` and/or `requestId`, so the key is `nil` for them. SwiftData
/// uniqueness can't tell "many legitimate nils" apart from "duplicates,"
/// so we enforce the constraint in `SamplePersister` instead. ccusage
/// makes the same trade — its `processedHashes` Set is the only guard
/// (`apps/ccusage/src/data-loader.ts:530-540`).
@Model
public final class TokenSample {
    // Indexes for the predicates Pacer actually evaluates.
    //
    // - `dedupKey` alone: the persister's per-cycle dedup pass loads
    //   every key into memory once, but ad-hoc queries (and the
    //   alias-migration's `projectPath` walks) benefit too.
    // - `sessionId`: SessionInfoRecomputer fetches per-session
    //   samples; without an index this was a full-table scan per
    //   session id, with hundreds of session ids per migration.
    // - `(date, model)` compound: AggregateRecomputer's per-pair
    //   upsert path. The date column also helps any view-level
    //   range filter that lands on TokenSample directly.
    // - `projectPath`: alias-migration walks filter by exact match;
    //   also helps any future view that queries samples by project.
    // - `sampledAt`: NowStrip's `latestSampleProbe`
    //   (fetchLimit=1, sortBy sampledAt desc) was doing a full-table
    //   sort on every render to find the most-recent sample for the
    //   freshness chip. With ~500K rows on a power user's DB that's
    //   ~5ms each time — cheap individually but compounds across
    //   live-activity refreshes. The index makes it instant.
    //   HourlyAggregateRecomputer also predicates on `sampledAt`
    //   indirectly via the calendar-hour filter inside the per-pair
    //   path, so this index helps that scan-tick work too.
    #Index<TokenSample>(
        [\.dedupKey],
        [\.sessionId],
        [\.date, \.model],
        [\.projectPath],
        [\.sampledAt],
        [\.accountId],
        // The scoped "newest turn" probe — the Now tile's last-activity line
        // and the toolbar's liveness pill. `[\.accountId]` alone narrows to one
        // account and then sorts every one of its rows to find the newest;
        // `[\.sampledAt]` alone walks the other account's rows to skip them.
        // This is the biggest table in the store, so it gets the compound.
        [\.accountId, \.sampledAt]
    )

    public var sampledAt: Date
    /// `YYYY-MM-DD` in the user's local timezone at the moment the entry
    /// was written. Pre-formatted so daily aggregation is a string-equality
    /// group-by — matches ccusage's `formatDate(..., DEFAULT_LOCALE)`
    /// at `data-loader.ts:824` (DEFAULT_LOCALE is `en-CA` precisely
    /// because it serializes as YYYY-MM-DD; see `_consts.ts:130`).
    public var date: String
    public var model: String
    public var inputTokens: Int64
    public var outputTokens: Int64
    public var cacheReadTokens: Int64
    /// 5-minute and 1-hour ephemeral cache-creation tiers, kept separate
    /// because Anthropic prices them at different rates. ccusage
    /// flattens these into a single `cache_creation_input_tokens` field
    /// (`data-loader.ts:176`); we keep the split. Older Claude Code
    /// lines that only emit the flat sum land entirely in `5m` (cheaper
    /// tier — never over-estimate).
    public var cacheCreation5mTokens: Int64
    public var cacheCreation1hTokens: Int64
    /// Claude Code's `costUSD` if the JSONL line carried one. Anthropic
    /// doesn't always populate it (older entries lack it entirely),
    /// which is why `CostMode.auto` exists as a hybrid path.
    public var sourceCostUSD: Double?
    /// `${messageId}:${requestId}` when both are present. The
    /// single-most-important correctness field: resumed sessions spawn
    /// new JSONL files that replay prior turns, and without this guard
    /// daily costs inflate 2–3× for active users.
    public var dedupKey: String?
    public var sessionId: String?
    /// Canonicalized project path. Mutated by alias migrations as
    /// the user's alias graph changes — always reflects the current
    /// canonical for this sample's cwd.
    public var projectPath: String?
    /// The raw `cwd` that Claude Code wrote in the JSONL line.
    /// Set once at insert time, **never** rewritten by alias
    /// migrations. Together with the alias graph, this is what lets
    /// `ProjectDetailView` show a sub-path breakdown (e.g.
    /// `local/potato` and `integrations/homeassistant` inside the
    /// `support-infra` repo) — the canonical path alone has lost
    /// that information.
    ///
    /// Nil for rows that were inserted before this field existed.
    /// `SamplePersister.preloadFromStore` backfills those at startup
    /// (`originalProjectPath := projectPath`) so the field reads
    /// non-nil for every row from the user's perspective, even if
    /// historical samples lose their pre-canonicalization detail.
    public var originalProjectPath: String?
    public var ccVersion: String?

    /// Local hour 0–23, **stored at insert** the way `date` is.
    ///
    /// It used to be derived from `sampledAt` on every read, through whatever
    /// calendar was current at that moment. That makes it unstable: a DST
    /// boundary or timezone change silently re-buckets historical samples, so
    /// `HourlyAggregate` rows computed under the old derivation end up holding
    /// another hour's numbers. Measured on a real store as 64 of 1,440 buckets
    /// wrong — one hour 289k output too low while its neighbour ran 253k too
    /// high — with the daily rollup unaffected precisely because `date` is
    /// stored rather than derived.
    ///
    /// `-1` means "written before this field existed"; readers fall back to
    /// deriving it, and the `costRecomputeVersion` walk backfills.
    public var localHour: Int = -1

    /// Which account this turn was billed to (`Account.id` — the org id),
    /// or nil when Pacer could not tell.
    ///
    /// Nil is a real, expected, permanent state, not a bug to be tidied
    /// away: every row written before the account trail existed has no
    /// account, and no amount of re-reading the transcripts can recover it
    /// (Claude Code's JSONL carries no account identity on billable turns).
    /// Read sites must show unattributed usage as unattributed. Folding it
    /// into whichever account is convenient would produce a per-account cost
    /// split that is confidently wrong — the `$0`-for-a-missing-price
    /// failure shape, where a legal-looking number means nothing ever
    /// revisits it.
    ///
    /// Set at insert by `SamplePersister` from `AccountTrail`; see
    /// `AccountActivation` for why attribution has to be recorded live.
    public var accountId: String?

    /// `usage.speed` — `"fast"` for a fast-mode turn, which bills at a
    /// premium (#218); nil or `"standard"` otherwise.
    public var speed: String?
    /// `usage.inference_geo` — `"us"` for a US-residency turn (1.1x on
    /// Claude 4.6+); nil otherwise.
    public var inferenceGeo: String?
    /// `usage.output_tokens_details.thinking_tokens` (#362): the thinking share
    /// of `outputTokens`, already inside it and already priced. Nil = not
    /// reported: every row ingested before the field was parsed (never
    /// backfilled) and every line without it. 0 only when reported as 0.
    public var thinkingTokens: Int?

    public init(
        sampledAt: Date,
        date: String,
        model: String,
        inputTokens: Int64,
        outputTokens: Int64,
        cacheReadTokens: Int64,
        cacheCreation5mTokens: Int64,
        cacheCreation1hTokens: Int64,
        sourceCostUSD: Double? = nil,
        dedupKey: String? = nil,
        sessionId: String? = nil,
        projectPath: String? = nil,
        originalProjectPath: String? = nil,
        ccVersion: String? = nil
    ) {
        self.sampledAt = sampledAt
        self.date = date
        self.model = model
        self.inputTokens = inputTokens
        self.outputTokens = outputTokens
        self.cacheReadTokens = cacheReadTokens
        self.cacheCreation5mTokens = cacheCreation5mTokens
        self.cacheCreation1hTokens = cacheCreation1hTokens
        self.sourceCostUSD = sourceCostUSD
        self.dedupKey = dedupKey
        self.sessionId = sessionId
        self.projectPath = projectPath
        self.originalProjectPath = originalProjectPath
        self.ccVersion = ccVersion
        self.localHour = Calendar.current.component(.hour, from: sampledAt)
    }
}

extension TokenSample {
    /// Shared YYYY-MM-DD formatter pinned to the user's current
    /// timezone. en_US_POSIX so output is locale-deterministic — same
    /// reason ccusage pins to en-CA at `_consts.ts:130`. Apple
    /// documents `DateFormatter.string(from:)` as thread-safe so long
    /// as the formatter isn't being mutated; we never mutate after
    /// init, so a single shared instance is fine and avoids the
    /// per-call allocation cost that matters during a 500K-row full
    /// historical scan.
    private static let sharedDateFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.timeZone = .current
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()

    public static func formatDate(_ instant: Date) -> String {
        sharedDateFormatter.string(from: instant)
    }

    /// Override-timezone form, used by tests and the eventual
    /// `--timezone` setting. Allocates a one-shot formatter when the
    /// TZ doesn't match the cached one — acceptable, this is not the
    /// hot path.
    public static func formatDate(_ instant: Date, timeZone: TimeZone) -> String {
        if timeZone == .current {
            return sharedDateFormatter.string(from: instant)
        }
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.calendar = Calendar(identifier: .gregorian)
        f.timeZone = timeZone
        f.dateFormat = "yyyy-MM-dd"
        return f.string(from: instant)
    }

    /// Construct from a parsed JSONL entry. The local-date string is
    /// pre-computed here so we don't pay the formatter cost on every
    /// daily-rollup query.
    public convenience init(from entry: ParsedUsageEntry) {
        self.init(
            sampledAt: entry.timestamp,
            date: TokenSample.formatDate(entry.timestamp),
            model: entry.model,
            inputTokens: entry.breakdown.inputTokens,
            outputTokens: entry.breakdown.outputTokens,
            cacheReadTokens: entry.breakdown.cacheReadTokens,
            cacheCreation5mTokens: entry.breakdown.cacheCreation5mTokens,
            cacheCreation1hTokens: entry.breakdown.cacheCreation1hTokens,
            sourceCostUSD: entry.storedCostUSD,
            dedupKey: entry.dedupKey,
            sessionId: entry.sessionId,
            projectPath: entry.projectPath,
            originalProjectPath: entry.originalProjectPath,
            ccVersion: entry.claudeCodeVersion
        )
        self.speed = entry.speed
        self.inferenceGeo = entry.inferenceGeo
        self.thinkingTokens = entry.thinkingTokens
    }
}
