import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Pace charts for every rate-limit window the account has — the fixed
/// account-wide 5-hour and 7-day blocks AND every scoped per-model window
/// Anthropic reports (`limits[]`, e.g. a "Fable" weekly cap). Each window
/// renders as an identical `PaceColumn`: the same used%/pace hero, status +
/// burn chips, projection overlay, and tap-to-compare — there is no separate
/// lesser treatment for scoped windows.
///
/// **Fully dynamic.** Nothing enumerates model names, kinds, or a window
/// count. The fixed pair comes from `RateLimitSample`; the scoped columns are
/// discovered from the latest poll's model/surface-scoped `UsageLimitSample`
/// rows. A window Anthropic adds appears as a new column with zero code change;
/// a window that disappears simply drops out of the latest batch.
///
/// The chart itself lives in `PacerUI.PaceChartView` so the widget extension
/// and the menu-bar popover render the exact same SwiftUI view. This card just
/// sources each window's data and arranges the columns.
struct PaceChartCard: View {
    /// Open the compare-models modal for a window key — `"five_hour"` /
    /// `"seven_day"` for the fixed blocks, or a scoped `limits[]` identity for a
    /// per-model window. Wired by the dashboard to its modal-navigation root, so
    /// every column (fixed + scoped) presents through the same house modal.
    /// Window key plus the account it belongs to — the all-accounts view can
    /// show two accounts' 5-hour columns at once, and they open different
    /// comparisons.
    let onCompare: ((String, String?) -> Void)?

    /// 8-day window of fixed rate-limit samples. Body never walks the arrays:
    /// `PaceSeriesPrep` reduces them off the main actor once per change and
    /// once a minute (`prepared`), and the body assembles columns from that.
    ///
    /// **Loaded on a signal, not through `@Query`.** `@Query` re-runs when the
    /// context changes, and Pacer's context changes on every scan cycle
    /// because that's when token samples are written. These two series total
    /// ~25,700 rows over 8 days, so every unrelated save re-materialized all of
    /// them on the main thread while the Dashboard was open. Measured at
    /// **103.9% CPU with the window open against 0.0% with it closed** — the
    /// window being open was the entire difference.
    ///
    /// Rate-limit rows only change when the OAuth poller writes, roughly every
    /// five minutes, so `RateLimitWriteSignal` decides when to reload.
    /// One account's loaded series. Usually there is exactly one — a picked
    /// scope, or a machine that runs its accounts one at a time — and then
    /// `label` is nil and nothing is decorated. Under "all accounts" on a
    /// machine that runs them in parallel there is one per account, and the
    /// columns say whose they are.
    struct AccountSeries: Identifiable, Sendable {
        let accountId: String?
        let label: String?
        var fixed: [LimitSamplePoint] = []
        var scoped: [ScopedSamplePoint] = []
        var windows: [ScopedWindowRow] = []
        var loadedThrough: Date?
        /// See `PaceSeriesCache.Series.writeGeneration`.
        var writeGeneration: UInt64?
        var id: String { accountId ?? "" }
    }

    @State private var series: [AccountSeries] = []

    /// Bumped every time `series` is replaced, so a reduction built from an
    /// older one is never drawn against a newer one.
    @State private var seriesGeneration: UInt64 = 0

    /// `series` reduced to what the columns draw (`PaceSeriesPrep`), built
    /// off the main actor (#367).
    ///
    /// The body used to derive it from the raw points on every pass: 38,448
    /// points on a four-account store, several walks each, 100–150 ms of main
    /// thread on a Debug build. And the body ran on every poll's account save,
    /// every top-up, every forecast pass and every minute: ~300 stalls an hour
    /// with the dashboard open. Now a reload builds it with the series and
    /// assigns both together, and the minute tick rebuilds it at the new
    /// clock before advancing `minute`, so the body only looks values up.
    @State private var prepared: Prepared?

    struct Prepared: Equatable {
        /// The `seriesGeneration` it was built from.
        let generation: UInt64
        /// One per `series` entry, in the same order.
        let series: [PaceSeriesPrep]
    }

    /// The one case the body builds the reduction itself: the first frame of
    /// a card seeded from `PaceSeriesCache` (a tab switch back), before any
    /// reload or tick has built one. That is the work the old body did on
    /// every pass, done once; a reference so the body can fill it (`@State`
    /// cannot be written during a render), and nothing displays it.
    private final class FirstRenderMemo {
        var value: Prepared?
    }
    @State private var firstRenderMemo = FirstRenderMemo()

    /// Bumped at the start of every `reload`, so one that finishes after a
    /// newer one started (the reduction is a second suspension) is dropped
    /// rather than putting older rows back on screen.
    @State private var reloadSequence: UInt64 = 0

    /// When accounts that are *not* drawn here had their meter fall to zero
    /// mid-cycle, near a fall of one that is (#594): what tells "this
    /// account used a limit reset" from Anthropic resetting everyone, when
    /// only one account's history is loaded. An input of the reduction, read
    /// by `reload` and `tick`, never by `body`; under "all accounts" every
    /// account is drawn and this stays empty.
    @State private var fallsElsewhere: [Date] = []

    /// What the store was last asked for `fallsElsewhere` (the accounts not
    /// drawn and the uses found), kept once every one of those uses is old
    /// enough that no later reading can change the answer. The same question
    /// is then not asked again: a use stays on the chart for the rest of its
    /// cycle, and without this every reload in that week would re-read the
    /// other accounts' rows around it. Nothing displays it.
    @State private var fallsElsewhereSettled: String?

    /// Body passes and reductions, summed and logged every ten minutes while
    /// the card is up, so the cost of drawing it is a number in the log
    /// rather than an inference from stalls. Nothing displays it.
    @State private var drawStats = DrawStats()

    /// The newest scoped `limits[]` rows, newest first — just enough to resolve
    /// the latest poll's batch, which is what decides the scoped column set.
    /// Whole rows: the label, group→duration, binding flag and severity all
    /// read fields a columnar projection wouldn't fetch.
    /// The newest poll's scoped rows for this account, loaded alongside the
    /// history rather than through `@Query`.
    ///
    /// It *was* a `@Query`, scoped by account. A `@Query` predicate is fixed at
    /// init, so on a scope change it kept returning the previous account's
    /// windows until something forced a rebuild — and forcing that rebuild
    /// (`.id` on the scope) threw away the card's measured grid width, so the
    /// three columns re-laid out as a lopsided 2+1 and stayed that way. Loading
    /// it here means the card has no account-dependent query at all, needs no
    /// identity change, and keeps its layout.

    /// For naming whose windows these are, and which to draw under "all
    /// accounts".
    ///
    /// **Not a `@Query` (#428).** The poller rewrites an account's row (its
    /// latest readings) on every poll, and a `@Query<Account>` re-fetched on
    /// the main thread and re-ran this whole card for each one, while every
    /// display slept too: about 680 invalidations of the card per poll, and
    /// polls land about every 45 s. Now `AccountsReader`, a child that draws
    /// nothing, reads the rows off the main actor when
    /// `AccountList.dashboardGeneration` moves (any account write, held while
    /// every display sleeps and delivered once on wake). Only that child's
    /// `body` reads the generation, so a poll re-runs it and not this card,
    /// and what it read is assigned here only when something this card shows
    /// changed, which a poll never does. Read from this card's own container,
    /// not `AccountList`'s, because a render draws it against fixtures of its
    /// own.
    @State private var accountsRead: [AccountHeading]?
    /// The first frame's accounts, read while the body runs, as the `@Query`
    /// was: drawing the first frame without them would change `scopeKey` a
    /// frame later and load the series twice. The same shape, and the same
    /// reason, as `firstRenderMemo`; nothing displays it.
    private final class FirstAccountsMemo {
        var value: [AccountHeading]?
    }
    @State private var firstAccounts = FirstAccountsMemo()

    private var accounts: [AccountHeading] {
        if let accountsRead { return accountsRead }
        if let value = firstAccounts.value { return value }
        let value = AccountHeading.all(in: ModelContext(modelContext.container)) ?? []
        firstAccounts.value = value
        return value
    }

    /// What `AccountsReader` read: kept only when it differs from what is
    /// shown, so an unchanged read redraws nothing.
    private func accountsDidRead(_ read: [AccountHeading]) {
        guard read != accounts else { return }
        accountsRead = read
    }

    /// Turn counts and date spans per account — the other half of what the
    /// separate Accounts card used to show, now folded into this card's
    /// per-account header.
    @State private var accountTotals = AccountTotalsStatus.shared
    @State private var scope = UsageScope.shared

    /// What actually decides the card's contents: the account the user picked
    /// (nil for "all") and the accounts that resolves to drawing.
    ///
    /// Keyed on the *targets*, not on `limitAccountId`. On "all accounts" with
    /// several logins the card draws every one of them whichever is active, but
    /// `limitAccountId` follows the active login — so a `cswap` switch or a
    /// Claude Code re-login changed the key, wiped the card to "Loading
    /// history…" for most of a second and redrew the identical charts. The card
    /// collapsing and regrowing by a few hundred points shoved everything under
    /// it up and back down: the dashboard's "occasional flicker", matched
    /// second-for-second in the log against "reconciling active account".
    private var scopeKey: String {
        let targets = loadTargets().map { $0.accountId ?? "-" }.joined(separator: ",")
        return "\(scope.accountId ?? "all")|\(targets)"
    }

    private static func pickedPart(of key: String) -> Substring {
        key.split(separator: "|", maxSplits: 1).first ?? ""
    }

    /// Rate limits belong to a *login*, so "all accounts" cannot combine them —
    /// two 5-hour windows do not sum into a third. The card falls back to the
    /// active login, which is what every gauge showed before accounts existed
    /// and is still the only defensible single answer. Unlabelled, though, it
    /// reads as "all accounts' limits", which is the one thing it is not.
    private var limitOwnerNote: String? {
        guard accounts.count > 1, limitAccountId != nil else { return nil }
        guard UsageScope.shared.accountId == nil else { return nil }   // a picked scope names itself
        guard series.count <= 1 else { return nil }                    // both are on screen
        let owner = accounts.first { $0.id == limitAccountId }?.label ?? "the active account"
        return "Rate limits are one login's — showing \(owner). Pick an account above for its own."
    }

    /// Scoped rows over the same 8-day window the fixed query uses — the
    /// actual-usage line under each scoped column. Separate from the batch
    /// query because the two want opposite things: the batch needs whole rows
    /// but only the newest few, while the line needs thousands of rows but
    /// only four scalars, so this one is columnar (see `docs/perf-tuning.md`).
    ///
    /// It has no `fetchLimit` on purpose. A flat cap here is a *cap on how much
    /// of the cycle you can see*: at the real poll cadence (~1/min) and one row
    /// per limit per poll, 600 rows is about three hours — 2% of a weekly
    /// window — so the scoped line rendered as a stub near "now" no matter how
    /// long the cycle had been running. The 8-day cutoff bounds it by time
    /// instead, which is the bound that matches what the chart draws.

    @Environment(\.modelContext) private var modelContext

    /// The shared intelligence engine — single source of the forecast
    /// trajectories (the dashed overlay; the compare-models modal asks the
    /// engine itself), with each model's accuracy coming from the engine's
    /// persisted per-user track record.
    @Environment(\.usageEngines) private var engines

    /// Forecast trajectory per window, refreshed when the engine refits. Keyed
    /// by window key (fixed name or scoped identity) — the fixed and scoped key
    /// spaces never collide.
    @State private var projections: [String: WindowProjection] = [:]
    /// Per-window outlook (projected end-of-window + band, crossing range,
    /// cycle frequency facts) for the caption line under each chart.
    @State private var outlooks: [String: UsageIntelligenceEngine.BurnOutlook] = [:]
    @State private var endEstimates: [String: Estimate] = [:]

    struct WindowProjection: Equatable, Sendable {
        /// The selected model's raw forward trajectory (origin = the engine's
        /// last-refit snapshot). Re-anchored onto the live actual tail at
        /// render time in `liveChartData` so the dashed line continues the
        /// solid one seamlessly.
        var trajectory: BurnTrajectory.Trajectory
    }

    /// Which account's windows this chart draws — the picked scope, else the
    /// active login. Taken as a parameter, not read from `UsageScope` in here:
    /// a `@Query` predicate is captured once at init, so a card that read the
    /// scope itself would stay pinned to whichever account was selected when
    /// it first appeared.
    let limitAccountId: String?

    init(limitAccountId: String? = nil, onCompare: ((String, String?) -> Void)? = nil) {
        self.limitAccountId = limitAccountId
        self.onCompare = onCompare
        // Seed from what this session already loaded, so the first frame draws
        // the charts rather than "Loading history…" — see
        // `PaceSeriesCache.lastTargets`. `reload()` still runs on appear and
        // tops up incrementally from `loadedThrough`.
        let cache = PaceSeriesCache.shared
        if let targets = cache.lastTargets(forPickedScope: UsageScope.shared.accountId) {
            let seeded = targets.map { target -> AccountSeries in
                let c = cache.series(for: target.accountId)
                return AccountSeries(accountId: target.accountId, label: target.label,
                                     fixed: c.fixed, scoped: c.scoped, windows: c.windows,
                                     loadedThrough: c.loadedThrough,
                                     writeGeneration: c.writeGeneration)
            }
            if seeded.allSatisfy({ $0.loadedThrough != nil }) {
                _series = State(initialValue: seeded)
                // With the series it was read for, so the first frame does
                // not say "limit reset used" of a fall every account had.
                _fallsElsewhere = State(
                    initialValue: cache.resetFallsElsewhere(forPickedScope: UsageScope.shared.accountId))
            }
        }
    }

    /// Newest rate-limit write, fixed or scoped, by any account — the trigger
    /// for a reload. Deliberately **unscoped**: it decides *when* to reload,
    /// not what to show, and any account's poll is a fine reason to top up;
    /// the top-up itself is scoped. See `RateLimitWriteSignal`.
    private var reloadSignal: UInt64 { RateLimitWriteSignal.shared.dashboardGeneration }

    /// Load the two 8-day series. Called on appear and whenever a new
    /// rate-limit sample lands — not on every context change.
    ///
    /// The cutoff is computed here rather than held from `init` so the window
    /// stays 8 days wide however long Pacer has been open; a stored constant
    /// would keep its launch-day value and widen the query by a day per day.
    /// Newest sample already loaded. `nil` means nothing has been loaded yet,
    /// which is the only case that reads all 8 days.
    /// True only while the first, full-window fetch for this account is in
    /// flight — so the card says "loading" rather than showing the cold-start
    /// empty state, which reads as "this account has no data".
    @State private var isLoading = false
    /// Whether this machine runs its accounts in parallel — recomputed with the
    /// series, since it decides how many there are.

    /// The `scopeKey` the loaded (or in-flight) `series` belongs to.
    ///
    /// Mount used to load the card twice: a value resolved during mount was
    /// part of `scopeKey`, so the key changed mid-mount, the `.onChange` below
    /// fired, and it threw away the load that was still in flight to start an
    /// identical one. Recording the key at the top of `reload()`
    /// (synchronously, before the first suspension) makes that second pass a
    /// no-op — and keeps doing so for whatever else joins the key later.
    @State private var loadedScopeKey: String?

    /// Minutes since the card appeared, read in `body`.
    ///
    /// Everything this card draws is judged against `Date()`: where "now"
    /// sits in each cycle, the pace target, the on-pace verdict, "resets in",
    /// "read 3m ago", and the roll into "awaiting a new cycle". The body
    /// re-ran only on data, which on an idle machine is one poll every ten
    /// minutes, and never when polling has stopped (#140).
    @State private var minute = 0

    /// The `RateLimitWriteSignal.historyGeneration` `series` was read at. A
    /// fold or adoption adds rows older than the loaded tail, which a top-up
    /// cannot fetch, so a changed value means read the whole window again.
    @State private var loadedHistory = RateLimitWriteSignal.shared.historyGeneration

    /// When the last write-triggered reload started; nothing displays it.
    @State private var lastReloadStartedAt: Date?

    /// Least time between two write-triggered reloads. Writes arrive in
    /// bursts (several tokens per account, polled seconds apart), and each
    /// reload is fetches plus, when anything changed, a body over tens of
    /// thousands of points (#239). Anchored on the last reload's *start*, so a
    /// steady stream of writes delays one by at most this, never indefinitely.
    static let reloadSpacing: TimeInterval = 2

    /// Load the two 8-day series **off the main actor**.
    ///
    /// This used to be `@MainActor` and fetch `@Model` rows straight into
    /// `@State`. On a busy account that is ~12,500 fixed and ~19,000 scoped
    /// rows, and SwiftData faults whole objects at roughly 66 µs each however
    /// few properties you ask for — so about two seconds of frozen window.
    /// That was survivable while it happened on appear and then incrementally;
    /// it stopped being survivable when switching accounts started causing it,
    /// because a freeze you cause by clicking something reads as a broken app.
    ///
    /// So the fetch happens on `@ScanActor` with its own `ModelContext` and
    /// only `LimitSamplePoint`/`ScopedSamplePoint` values cross back — the
    /// shape `AccountTotals` and `TokenPoolStatus` already use. The card
    /// renders whatever it has meanwhile.
    private func reload() async {
        var fetchMillis: [(account: String, kind: String, rows: Int, ms: Int, detail: String)] = []
        // The container the view is actually hosted in, not the process-wide
        // on-disk one.
        //
        // They are the same object in the running app, and different in the
        // two modes that matter: screenshot mode renders a synthetic fixture,
        // and asking for the shared container there reached past it into the
        // user's real store — so the README's pace chart was drawn from real
        // rate-limit history while every number beside it came from the
        // fixture. Non-deterministic, and real data in a public repo.
        let container = modelContext.container
        // Before the first `await`, so a `scopeKey` change caused by this call
        // itself cannot race ahead of it. See `loadedScopeKey`.
        let key = scopeKey
        loadedScopeKey = key
        reloadSequence &+= 1
        let sequence = reloadSequence
        let history = RateLimitWriteSignal.shared.historyGeneration
        let historyRewritten = history != loadedHistory
        loadedHistory = history
        let targets = loadTargets()
        let started = Date()
        isLoading = series.isEmpty

        var next: [AccountSeries] = []
        // Whether anything drawn differs from `series`. When nothing does, the
        // assignment is skipped: `AccountSeries` is not `Equatable`, so even an
        // identical array re-runs the chart body over every point.
        var changed = historyRewritten
            || targets.map(\.accountId) != series.map(\.accountId)
            || targets.map(\.label) != series.map(\.label)
        for target in targets {
            var entry = (historyRewritten ? nil : series.first { $0.accountId == target.accountId })
                ?? AccountSeries(accountId: target.accountId, label: target.label)
            entry = AccountSeries(accountId: target.accountId, label: target.label,
                                  fixed: entry.fixed, scoped: entry.scoped,
                                  windows: entry.windows, loadedThrough: entry.loadedThrough,
                                  writeGeneration: entry.writeGeneration)

            // Seed from the cross-rebuild cache before deciding what to fetch:
            // flipping back to an account already loaded this session becomes
            // an incremental top-up rather than another full window.
            if entry.loadedThrough == nil {
                let cached = PaceSeriesCache.shared.series(for: target.accountId)
                if cached.loadedThrough != nil {
                    entry.fixed = cached.fixed
                    entry.scoped = cached.scoped
                    entry.windows = cached.windows
                    entry.loadedThrough = cached.loadedThrough
                    entry.writeGeneration = cached.writeGeneration
                }
            }

            let through = entry.loadedThrough
            let account = target.accountId
            // Read before the fetch: a write landing during it bumps the
            // generation past this, and the next reload fetches it.
            let written = account.map { RateLimitWriteSignal.shared.generation(of: $0) }
            // Nothing written for this account since its series was read, so a
            // top-up would return nothing (#239). An unresolved account (nil)
            // has no generation and always fetches.
            if through != nil, let written, entry.writeGeneration == written {
                fetchMillis.append((account.map { String($0.suffix(4)) } ?? "all",
                                    "unchanged", 0, 0, ""))
                next.append(entry)
                continue
            }
            let fetchStarted = Date()
            // The merge goes with the fetch, off the main actor: prepending a
            // top-up to ~27,000 points and trimming what aged out is a copy
            // and a walk of the whole series, and on the main actor it was
            // one more stall per poll.
            let base = entry
            let incremental = through != nil
            let fetched = await RenderReadiness.task("pace-chart", priority: .userInitiated) {
                let loaded = await Self.load(container: container, account: account, through: through)
                let merged = Self.merge(base, with: loaded, incremental: incremental)
                return (entry: merged.entry, changed: merged.changed,
                        rows: loaded.fixed.count + loaded.scoped.count, timings: loaded.timings)
            }.value
            // Per-target detail, because the aggregate line below cannot say
            // which of two accounts was slow, whether it was a cold read or a
            // top-up, or how many rows came back. About 6% of these exceed a
            // second and the cause is not yet known — it is *not* contention
            // with the poller's writes, which was the obvious guess and is
            // ruled out (slow loads sit near a write 35% of the time, fast
            // ones 39%). Recorded so the next look is one pass rather than
            // another round of hypotheses.
            let breakdown = fetched.timings.sorted { $0.value > $1.value }
                .map { "\($0.key):\($0.value)" }.joined(separator: ",")
            fetchMillis.append((account.map { String($0.suffix(4)) } ?? "all",
                                incremental ? "top-up" : "cold",
                                fetched.rows,
                                Int(Date().timeIntervalSince(fetchStarted) * 1000),
                                breakdown))
            if fetched.changed { changed = true }
            entry = fetched.entry
            entry.writeGeneration = written
            PaceSeriesCache.shared.store(
                .init(fixed: entry.fixed, scoped: entry.scoped, windows: entry.windows,
                      loadedThrough: entry.loadedThrough, writeGeneration: written),
                for: target.accountId)
            next.append(entry)
        }

        // A reload for a scope the user has since left finishes whenever its
        // fetch does. A cold read of the old account landing after the new
        // one's put its charts under the new label, with nothing to correct
        // it until the next write. The per-account cache above is still right.
        guard loadedScopeKey == key, reloadSequence == sequence else { return }
        if changed {
            // Reduced before it is shown, and both assigned in one main-actor
            // turn: a body between the two would have to reduce the new series
            // itself, on the main thread, which is the work this moves off it.
            var reduction = await Self.prepareOffMain(next, elsewhere: fallsElsewhere, priority: .userInitiated)
            drawStats.notePrep(reduction.ms, offMain: true)
            Self.logIfSlowPrep(reduction.ms, series: next, reason: "reload")
            guard loadedScopeKey == key, reloadSequence == sequence else { return }
            // A fall on a drawn account, with other accounts not drawn: did
            // they fall too (#594)? Rare, so the store is only asked then.
            let drawn = Set(next.compactMap(\.accountId))
            let others = accounts.map(\.id).filter { !drawn.contains($0) }
            let uses = reduction.series.flatMap(\.resetUseTimes).sorted()
            let useStamps: [String] = uses.map { String(Int($0.timeIntervalSince1970)) }
            let asked: String = others.joined(separator: ",") + "|" + useStamps.joined(separator: ",")
            if uses.isEmpty || others.isEmpty {
                fallsElsewhereSettled = nil
                if !fallsElsewhere.isEmpty {
                    fallsElsewhere = []
                    reduction.series = PaceSeriesPrep.resolvingResetUses(reduction.series, elsewhere: [])
                }
            } else if asked != fallsElsewhereSettled {
                let found = await RenderReadiness.task("pace-chart", priority: .userInitiated) {
                    LimitResetUse.fallsElsewhere(in: ModelContext(container), accounts: others, near: uses)
                }.value
                guard loadedScopeKey == key, reloadSequence == sequence else { return }
                // Another account's fall counts within `sharedWithin` of a
                // use, and its reading can land a poll later still: past
                // twice that, what the store says is final.
                let settleAfter = 2 * LimitResetUse.sharedWithin
                let settled = uses.allSatisfy { started.timeIntervalSince($0) > settleAfter }
                fallsElsewhereSettled = settled ? asked : nil
                if found != fallsElsewhere {
                    fallsElsewhere = found
                    reduction.series = PaceSeriesPrep.resolvingResetUses(reduction.series, elsewhere: found)
                }
            }
            PaceSeriesCache.shared.storeResetFallsElsewhere(
                fallsElsewhere, forPickedScope: UsageScope.shared.accountId)
            series = next
            seriesGeneration &+= 1
            prepared = Prepared(generation: seriesGeneration, series: reduction.series)
            firstRenderMemo.value = nil
        }
        isLoading = false
        PaceSeriesCache.shared.storeTargets(targets, forPickedScope: UsageScope.shared.accountId)
        // A pass that read nothing from the store is the common case now, and
        // logging each one would say so ~100 times an hour. Every pass that
        // did read is still logged, so the line count stays the measure.
        guard fetchMillis.contains(where: { $0.kind != "unchanged" }) else { return }

        // Built in steps: as one expression the type checker gives up.
        let totalMs = Int(Date().timeIntervalSince(started) * 1000)
        let retained: [String] = next.map { entry in
            let name = entry.accountId.map { String($0.suffix(4)) } ?? "all"
            return name + ":" + String(entry.fixed.count + entry.scoped.count)
        }
        let detail: [String] = fetchMillis.map { row in
            row.kind == "unchanged" ? "\(row.account) unchanged"
                : "\(row.account) \(row.kind) \(row.rows)row \(row.ms)ms {\(row.detail)}"
        }
        let summary = "loaded \(next.count) series in \(totalMs)ms"
            + " [" + retained.joined(separator: " ") + "]"
            + " fetch=[" + detail.joined(separator: " | ") + "]"
        Log.write("PaceChartCard", summary)
    }

    /// Which accounts this card should draw.
    ///
    /// A picked scope draws that account alone. "All accounts" draws every
    /// account — that is what the words say, and it is what someone asking the
    /// question wants to know.
    ///
    /// It used to draw only the active login unless `AccountParallelism` judged
    /// the accounts to be in use at the same time. The theory was that a
    /// dormant account's limits are not binding, so showing them is noise. In
    /// practice the opposite: the account you are *not* on is the one whose
    /// numbers you cannot see anywhere else, its weekly window is still filling
    /// and still resetting, and "all accounts" quietly showing one account is a
    /// label that lies. Parallelism is a fine input to *wording*; it is not a
    /// reason to withhold a chart.
    private func loadTargets() -> [(accountId: String?, label: String?)] {
        guard UsageScope.shared.accountId == nil, accounts.count > 1 else {
            return [(limitAccountId, nil)]
        }
        return accounts
            .sorted(by: Account.listOrder)
            .map { (accountId: Optional($0.id), label: Optional($0.shortLabel)) }
    }

    /// Fold a fetch into the series it tops up, or replace it on a cold read.
    /// Returns whether anything drawn changed. Off the main actor, beside the
    /// fetch: see `reload`.
    private nonisolated static func merge(_ base: AccountSeries, with loaded: Loaded,
                                          incremental: Bool) -> (entry: AccountSeries, changed: Bool) {
        var entry = base
        var changed = false
        if incremental {
            // A poll adds a handful of rows to an 8-day window of ~31,000, so
            // re-reading the whole window each time would re-materialize all
            // of them to learn about three. Newest-first order is preserved by
            // prepending, which is why the fetch is ordered the same way.
            if !loaded.fixed.isEmpty || !loaded.scoped.isEmpty { changed = true }
            if !loaded.fixed.isEmpty { entry.fixed = loaded.fixed + entry.fixed }
            if !loaded.scoped.isEmpty { entry.scoped = loaded.scoped + entry.scoped }
            if !loaded.windows.isEmpty, loaded.windows != entry.windows {
                entry.windows = loaded.windows
                changed = true
            }
            // Drop what has aged out, so the window stays 8 days rather than
            // growing for as long as Pacer is open.
            let kept = entry.fixed.count + entry.scoped.count
            entry.fixed.removeAll { $0.sampledAt < loaded.cutoff }
            entry.scoped.removeAll { $0.sampledAt < loaded.cutoff }
            if entry.fixed.count + entry.scoped.count != kept { changed = true }
        } else {
            entry.fixed = loaded.fixed
            entry.scoped = loaded.scoped
            entry.windows = loaded.windows
            changed = true
        }
        entry.loadedThrough = [entry.fixed.first?.sampledAt, entry.scoped.first?.sampledAt]
            .compactMap { $0 }.max() ?? entry.loadedThrough
        return (entry, changed)
    }

    /// Every series reduced at `now` (`PaceSeriesPrep`), and each account's
    /// used limit resets judged against the others' and `elsewhere`
    /// (`fallsElsewhere`).
    private nonisolated static func prepare(_ series: [AccountSeries], elsewhere: [Date],
                                            now: Date) -> [PaceSeriesPrep] {
        let each = series.map {
            PaceSeriesPrep.prepare(fixed: $0.fixed, scoped: $0.scoped, windows: $0.windows, now: now)
        }
        return PaceSeriesPrep.resolvingResetUses(each, elsewhere: elsewhere)
    }

    /// `prepare` on the cooperative pool, at the clock it starts at, with its
    /// cost.
    private static func prepareOffMain(_ series: [AccountSeries], elsewhere: [Date],
                                       priority: TaskPriority) async -> (series: [PaceSeriesPrep], ms: Int) {
        await RenderReadiness.task("pace-chart", priority: priority) {
            let started = Date()
            let built = Self.prepare(series, elsewhere: elsewhere, now: started)
            return (built, Int(Date().timeIntervalSince(started) * 1000))
        }.value
    }

    /// One line for a slow reduction. On the main thread (the first-frame
    /// fallback) anything a person would feel; off it, only what is worth
    /// knowing about as CPU.
    private static func logIfSlowPrep(_ ms: Int, series: [AccountSeries], reason: String, onMain: Bool = false) {
        guard ms >= (onMain ? 100 : 250) else { return }
        let points = series.reduce(0) { $0 + $1.fixed.count + $1.scoped.count }
        Log.write("PaceChartCard", "prepared \(series.count) series (\(points) points) in \(ms)ms "
                  + (onMain ? "on the main thread" : "off main") + " (\(reason))")
    }

    /// The reduction the body draws from: the one built with the series, else
    /// (the first frame after a seed from `PaceSeriesCache`) one built here,
    /// once.
    private func preparedSeries() -> [PaceSeriesPrep] {
        if let prepared, prepared.generation == seriesGeneration, prepared.series.count == series.count {
            return prepared.series
        }
        if let memo = firstRenderMemo.value, memo.generation == seriesGeneration, memo.series.count == series.count {
            return memo.series
        }
        let started = Date()
        let built = Self.prepare(series, elsewhere: fallsElsewhere, now: started)
        let ms = Int(Date().timeIntervalSince(started) * 1000)
        firstRenderMemo.value = Prepared(generation: seriesGeneration, series: built)
        drawStats.notePrep(ms, offMain: false)
        Self.logIfSlowPrep(ms, series: series, reason: "first frame", onMain: true)
        return built
    }

    /// The minute tick (#140): everything the card draws is judged against
    /// the clock — the line's "now" tail, the burn rate's half hour, "resets
    /// in", the roll into "awaiting a new cycle". The reduction is rebuilt at
    /// the new clock off the main actor, then it and `minute` change in one
    /// turn, so the body runs once for the tick.
    private func tick() async {
        let input = series
        let generation = seriesGeneration
        let reduction = await Self.prepareOffMain(input, elsewhere: fallsElsewhere, priority: .userInitiated)
        drawStats.notePrep(reduction.ms, offMain: true)
        Self.logIfSlowPrep(reduction.ms, series: input, reason: "minute")
        // A reload that replaced the series meanwhile brought its own.
        if generation == seriesGeneration, prepared != Prepared(generation: generation, series: reduction.series) {
            prepared = Prepared(generation: generation, series: reduction.series)
            firstRenderMemo.value = nil
        }
        minute += 1
        drawStats.flushIfDue()
    }

    /// Body passes and reductions over ten minutes, for one log line. Not
    /// `@Observable` and never read by a body: counters, not state.
    @MainActor
    final class DrawStats {
        private var since = Date()
        private var bodies = 0, bodyMs = 0, bodyMax = 0
        private var mainPreps = 0, mainPrepMs = 0
        private var offPreps = 0, offPrepMs = 0, offPrepMax = 0

        func noteBody(_ ms: Int) {
            bodies += 1; bodyMs += ms; bodyMax = max(bodyMax, ms)
        }

        func notePrep(_ ms: Int, offMain: Bool) {
            if offMain {
                offPreps += 1; offPrepMs += ms; offPrepMax = max(offPrepMax, ms)
            } else {
                mainPreps += 1; mainPrepMs += ms
            }
        }

        /// Six lines an hour while the dashboard is up, none while it is not.
        func flushIfDue(now: Date = Date()) {
            guard now.timeIntervalSince(since) >= 600 else { return }
            if bodies > 0 || mainPreps > 0 || offPreps > 0 {
                Log.write("PaceChartCard",
                          "last \(Int(now.timeIntervalSince(since) / 60)) min: \(bodies) body pass(es) "
                            + "\(bodyMs)ms (max \(bodyMax)ms), \(mainPreps) prep(s) on main \(mainPrepMs)ms, "
                            + "\(offPreps) off main \(offPrepMs)ms (max \(offPrepMax)ms)")
            }
            since = now
            bodies = 0; bodyMs = 0; bodyMax = 0
            mainPreps = 0; mainPrepMs = 0
            offPreps = 0; offPrepMs = 0; offPrepMax = 0
        }
    }

    private struct Loaded: Sendable {
        let fixed: [LimitSamplePoint]
        let scoped: [ScopedSamplePoint]
        /// The newest poll's scoped windows — the column set. Only populated
        /// on a cold load; an incremental top-up leaves the existing set alone
        /// unless it brought newer rows, which `latestBatch` sorts out.
        let windows: [ScopedWindowRow]
        let cutoff: Date
        /// Milliseconds per stage of the fetch, for the log line. Cheap enough
        /// to leave on: five `Date()` reads against a load that costs
        /// hundreds of milliseconds.
        let timings: [String: Int]
    }

    /// Deliberately **not** on `@ScanActor`. The first version was, and the
    /// same fetch that takes 59 ms against the store directly measured 1,120 ms
    /// in-app — it was not slow, it was queued behind the scan pipeline, which
    /// owns that actor and is at its busiest exactly when the dashboard first
    /// appears. A short-lived context of its own has no such queue, which is
    /// the same reason `PacerSnapshotBuilder` and `PacerUsageBuilder` are
    /// `nonisolated` and build their own.
    /// Deliberately **not** on `@ScanActor`. The first version was, and it
    /// queued behind the scan pipeline, which owns that actor and is at its
    /// busiest exactly when the dashboard first appears. A short-lived context
    /// of its own has no such queue — the same reason `PacerSnapshotBuilder`
    /// and `PacerUsageBuilder` are `nonisolated` and build their own.
    ///
    /// Two bounds here are about fetching what the card *draws*, which on a
    /// busy account is a third of what it used to read:
    ///
    /// - **The 5-hour window does not need eight days.** Both fixed windows
    ///   came from one 8-day fetch, but the 5h column only ever plots its
    ///   current five-hour cycle. Half the fixed rows were being materialised
    ///   to be filtered straight back out. The `(accountId, window, sampledAt)`
    ///   index serves both halves.
    /// - **Account-wide scoped rows are never charted.** The columns keep only
    ///   model/surface-scoped identities, but the history fetch took every
    ///   identity: on this machine `session||` and `weekly_all||` were 12,536
    ///   of 18,822 rows over eight days — two thirds of the scoped cost, drawn
    ///   nowhere.
    private nonisolated static func load(container: ModelContainer, account: String?,
                                         through: Date?) async -> Loaded {
        let context = ModelContext(container)
        let now = Date()
        let cutoff = now.addingTimeInterval(-8 * 86400)
        // Twice the 5-hour cycle, so a window whose reset has just rolled (or
        // whose `resets_at` is briefly stale) still has its whole cycle here.
        let fiveHourCutoff = through ?? now.addingTimeInterval(-12 * 3600)
        let longCutoff = through ?? cutoff

        var timings: [String: Int] = [:]
        func timed<T>(_ label: String, _ body: () -> T) -> T {
            let t = Date()
            let out = body()
            timings[label, default: 0] += Int(Date().timeIntervalSince(t) * 1000)
            return out
        }

        var fixed: [LimitSamplePoint] = []
        for (window, since) in [(RateLimitWindowName.fiveHour, fiveHourCutoff),
                                (RateLimitWindowName.sevenDay, longCutoff)] {
            var d = FetchDescriptor<RateLimitSample>(
                predicate: Self.fixedPredicate(account: account, window: window,
                                               since: since, incremental: through != nil))
            d.sortBy = [SortDescriptor(\.sampledAt, order: .reverse)]
            // Columnar projection: the card reads only these four scalars.
            d.propertiesToFetch = [\.window, \.sampledAt, \.resetsAt, \.usedPercentage]
            let rows = timed(window == RateLimitWindowName.fiveHour ? "5h" : "7d") {
                (try? context.fetch(d)) ?? []
            }
            fixed += timed("map") { rows.map(\.limitPoint) }
        }

        var scopedDescriptor = FetchDescriptor<UsageLimitSample>(
            predicate: Self.scopedPredicate(account: account, since: longCutoff,
                                            incremental: through != nil))
        scopedDescriptor.sortBy = [SortDescriptor(\.sampledAt, order: .reverse)]
        scopedDescriptor.propertiesToFetch = [\.identity, \.sampledAt, \.resetsAt, \.percent]
        let scopedModels = timed("scoped") { (try? context.fetch(scopedDescriptor)) ?? [] }
        let scoped = timed("map") { scopedModels.map(\.scopedPoint) }

        // The column set comes off the same rows — whole-row fields (label,
        // group, severity, the binding flag) that the columnar projection above
        // does not carry, so this is a second, tiny fetch of the newest batch.
        var latest = FetchDescriptor<UsageLimitSample>(
            predicate: Self.scopedPredicate(account: account, since: cutoff, incremental: false))
        latest.sortBy = [SortDescriptor(\.sampledAt, order: .reverse)]
        latest.fetchLimit = 120
        let windows = timed("latest") {
            ((try? context.fetch(latest)) ?? []).map(\.scopedWindowRow)
        }
        let sortedFixed = timed("sort") { fixed.sorted { $0.sampledAt > $1.sampledAt } }

        return Loaded(fixed: sortedFixed, scoped: scoped, windows: windows,
                      cutoff: cutoff, timings: timings)
    }

    /// `sampledAt >= since` for a cold load, `> since` for an incremental one
    /// — the incremental path is topping up past a row it already holds.
    private nonisolated static func fixedPredicate(
        account: String?, window: String, since: Date, incremental: Bool
    ) -> Predicate<RateLimitSample> {
        switch (account, incremental) {
        case let (a?, true):
            return #Predicate { $0.accountId == a && $0.window == window && $0.sampledAt > since }
        case let (a?, false):
            return #Predicate { $0.accountId == a && $0.window == window && $0.sampledAt >= since }
        case (nil, true):
            return #Predicate { $0.window == window && $0.sampledAt > since }
        case (nil, false):
            return #Predicate { $0.window == window && $0.sampledAt >= since }
        }
    }

    /// Model/surface-scoped rows only — the account-wide `session` and
    /// `weekly_all` identities duplicate the 5h/7d columns and are filtered out
    /// of the column set anyway, so reading their history is pure cost.
    private nonisolated static func scopedPredicate(
        account: String?, since: Date, incremental: Bool
    ) -> Predicate<UsageLimitSample> {
        switch (account, incremental) {
        case let (a?, true):
            return #Predicate {
                $0.accountId == a && $0.sampledAt > since
                    && ($0.modelId != nil || $0.modelDisplayName != nil || $0.surface != nil)
            }
        case let (a?, false):
            return #Predicate {
                $0.accountId == a && $0.sampledAt >= since
                    && ($0.modelId != nil || $0.modelDisplayName != nil || $0.surface != nil)
            }
        case (nil, true):
            return #Predicate {
                $0.sampledAt > since
                    && ($0.modelId != nil || $0.modelDisplayName != nil || $0.surface != nil)
            }
        case (nil, false):
            return #Predicate {
                $0.sampledAt >= since
                    && ($0.modelId != nil || $0.modelDisplayName != nil || $0.surface != nil)
            }
        }
    }

    // MARK: - Column model

    /// Everything one `PaceColumn` needs, sourced uniformly whether the window
    /// is a fixed block (`RateLimitSample`) or a scoped per-model cap
    /// (`UsageLimitSample`). The column view is source-agnostic.
    struct Column: Identifiable, Equatable {
        /// `"<accountId>|<windowKey>"`. Composite because the all-accounts view
        /// can list several accounts' windows at once and two of them share a
        /// window key — without the account, projections and taps would land on
        /// the wrong column.
        let id: String
        let accountId: String?
        let windowKey: String
        let title: String
        let duration: TimeInterval
        /// Current utilization: the live meter's value when there is one
        /// (`readout`), else the latest reading (nil ⇒ no sample yet — the
        /// genuine cold start).
        let usedPct: Double?
        /// The reading behind `usedPct` and the live value on it (#318), for
        /// the hover text, the dotted segment and the forecast's start.
        let readout: LiveMeterReadout?
        /// `usedPct` is the live meter's estimate: written with its decimal.
        var isEstimate: Bool { readout?.isEstimate ?? false }
        /// When that reading was taken.
        ///
        /// Needed because Pacer can only poll the account that currently owns
        /// `~/.claude/.credentials.json`. When `cswap` switches away — which it
        /// does automatically on hitting a limit — the previous account's
        /// readings simply stop, and without this the card goes on presenting
        /// the last one as if it were current. Seen for real: personal frozen
        /// at "87% · resets 12:20" eight minutes after the switch, while Claude
        /// Code was showing the *other* account's fresh window.
        let readingAt: Date?
        /// Newest reading Pacer holds for *any* account, so a column can tell
        /// "nothing has been polled lately" (everyone is quiet) from "this
        /// account stopped being polled" (the switched-away one).
        let newestAnyAccountAt: Date?
        /// This account's usual poll gap (`ReadingFreshness.typicalGap`). How far
        /// behind `newestAnyAccountAt` it may fall before it counts as stale is
        /// measured in its own gaps: the active lane is read about every minute,
        /// background accounts every ~6 (#302).
        let typicalPollGap: TimeInterval?
        /// Window rollover (nil ⇒ idle / server anchored no cycle).
        let resetsAt: Date?
        /// Measured burn from the latest readings (the last half hour, or the last
        /// ticks when it rose under 2 points in that time; see `RecentBurn`)
        /// (`RecentBurn.percentPerHour`, the figure `pacer report` prints as
        /// "now"), for the grey burn-rate chip. Nil below two readings.
        let recentBurn: Double?
        /// Projection-free actual line — the shared-image-parity base the
        /// column layers its forecast overlay onto.
        let baseChart: PaceChartView.Data?
        /// This scoped window is the one currently in effect for the account.
        /// Always false for fixed windows.
        let isActive: Bool
        /// This column's account is the one Claude Code is signed into right now.
        ///
        /// Without it the all-accounts card is two sets of numbers with no
        /// indication which one the terminal is actually reporting. That is not
        /// hypothetical: `cswap` switched accounts on hitting a limit, Claude
        /// Code started showing the new account's fresh window, and Pacer's
        /// other card still read 98% with a different reset — both correct,
        /// nothing on screen saying they were different accounts.
        ///
        /// False everywhere when only one account is drawn; a single-account
        /// card has nothing to disambiguate.
        let isActiveAccount: Bool
        /// Scoped windows only: a raised-severity tag ("warning"/"critical")
        /// when the server flags one. nil for fixed windows and normal rows.
        let severity: SeverityTag?
        let isScoped: Bool
        /// Where a limit reset emptied this window in its current cycle
        /// (#594): a ring each on the chart. Empty nearly always.
        var resetUses: [LimitResetUse] = []
        /// When this window says "limit reset used", if it does
        /// (`PaceSeriesPrep.Fixed.resetUsedAt`).
        var resetUsedAt: Date?

        struct SeverityTag: Equatable { let text: String; let band: UsageBand }
    }

    // MARK: - Column set

    /// True once any series has a reading — the card's "there is something to
    /// draw" test (`PaceSeriesPrep.hasReading`).
    private var hasAnyReading: Bool {
        preparedSeries().contains(where: \.hasReading)
    }

    /// The full ordered column set, arranged by a single comparator so the two
    /// account-wide heroes stay glued together: scoped **session**-side windows,
    /// then **5h**, then **7d**, then scoped **weekly**-side windows, then any
    /// longer/other scoped window — sorting on `(side, duration, displayName)`.
    /// A scoped window can never land between 5h and 7d because its `side` is
    /// always outside the adjacent `.fiveHour`/`.sevenDay` ranks
    /// (`PaceColumnLayout.scopedSide`). With no scoped rows this yields exactly
    /// `[5h, 7d]`, unchanged.
    /// Every column, across every account being drawn.
    ///
    /// Within an account the existing order is unchanged. Across accounts the
    /// groups stay whole — an account's windows are read together, and
    /// interleaving 5h(work), 5h(personal), 7d(work)… would make the card a
    /// puzzle. The active login leads.
    private func columns(now: Date) -> [Column] {
        typealias Side = PaceColumnLayout.Side
        // Everything here is a lookup in the reduction (`preparedSeries`) plus
        // the per-render inputs: the live meter's value, the labels, who is
        // signed in. The walks over the history happen off the main actor.
        let preps = preparedSeries()
        // The freshest thing Pacer knows, across every account — the yardstick a
        // column uses to tell "quiet everywhere" from "this one stopped".
        let newestAny = preps.compactMap(\.newestFixedAt).max()
        var out: [Column] = []
        for (entry, p) in zip(series, preps) {
            let pollGap = p.typicalPollGap
            var tagged: [(side: Side, col: Column)] = []
            // The account's latest poll had a 7-day window and no 5-hour one:
            // it has no 5-hour limit (verified Ultra, since 2026-10-30), so the
            // card shows no 5-hour column rather than one that reads as an
            // account that stopped being polled.
            if !p.hasNoFiveHourWindow {
                tagged.append(
                (.fiveHour, fixedColumn(entry, title: "5-hour", key: RateLimitWindowName.fiveHour,
                                        duration: PaceSeriesPrep.fiveHourDuration, window: p.fiveHour, now: now,
                                        newestAnyAccountAt: newestAny, typicalPollGap: pollGap)))
            }
            tagged += [
                (.sevenDay, fixedColumn(entry, title: "7-day", key: RateLimitWindowName.sevenDay,
                                        duration: PaceSeriesPrep.sevenDayDuration, window: p.sevenDay, now: now,
                                        newestAnyAccountAt: newestAny, typicalPollGap: pollGap)),
            ]
            // One per model/surface-scoped identity in the latest poll, in the
            // `latestBatch` order. The account-wide `session`/`weekly_all`
            // rows the fixed heroes own are excluded in the fetch (Decision C).
            for window in p.scoped {
                let row = window.row
                let duration = window.duration
                let severity: Column.SeverityTag? = row.severityValue.isElevated
                    ? .init(text: row.severity.lowercased(), band: row.displayBand)
                    : nil
                let side = PaceColumnLayout.scopedSide(
                    group: row.group, duration: duration,
                    fiveHourDuration: PaceSeriesPrep.fiveHourDuration,
                    sevenDayDuration: PaceSeriesPrep.sevenDayDuration)
                let readout = Self.readout(account: entry.accountId, key: row.identity,
                                           at: row.sampledAt, percent: row.percent,
                                           resetsAt: row.resetsAt, now: now)
                tagged.append((side, Column(
                    id: Self.columnID(entry.accountId, row.identity),
                    accountId: entry.accountId, windowKey: row.identity,
                    title: Self.decorate(row.label, with: entry.label),
                    duration: duration,
                    usedPct: readout.percent,
                    readout: readout,
                    // The readout's reading: the newer of this card's and the
                    // live meter's, so the "read … ago" label, the number and
                    // its hover are about one reading (#318).
                    readingAt: readout.reading.at, newestAnyAccountAt: newestAny,
                    typicalPollGap: pollGap,
                    resetsAt: row.resetsAt,
                    recentBurn: window.recentBurn,
                    baseChart: window.baseChart,
                    isActive: row.isActive, isActiveAccount: isActiveAccount(entry),
                    severity: severity, isScoped: true,
                    resetUses: window.resetUses, resetUsedAt: window.resetUsedAt)))
            }
            out += tagged
                .sorted { lhs, rhs in
                    if lhs.side != rhs.side { return lhs.side < rhs.side }
                    if lhs.col.duration != rhs.col.duration { return lhs.col.duration < rhs.col.duration }
                    if lhs.col.title != rhs.col.title {
                        return lhs.col.title.localizedCaseInsensitiveCompare(rhs.col.title) == .orderedAscending
                    }
                    return lhs.col.id < rhs.col.id
                }
                .map(\.col)
        }
        return out
    }

    /// Whether this series' account is the live login — only meaningful, and
    /// only marked, when more than one account is on screen.
    private func isActiveAccount(_ entry: AccountSeries) -> Bool {
        guard series.count > 1, let id = entry.accountId else { return false }
        return accounts.first { $0.isActive }?.id == id
    }

    /// `nonisolated` because a `View`'s statics inherit its `@MainActor`
    /// isolation, and this one is called from inside `askEngine` — off the main
    /// actor by design. It is a pure string join with nothing to protect.
    nonisolated static func columnID(_ accountId: String?, _ windowKey: String) -> String {
        "\(accountId ?? "")|\(windowKey)"
    }

    /// Only decorated when more than one account is on screen — a single
    /// account's card reads exactly as it always did.
    private static func decorate(_ title: String, with label: String?) -> String {
        guard let label else { return title }
        return "\(title) · \(label)"
    }

    /// One window's number through the shared live meter (#318). Read from
    /// `body` (through `columns`), so a new live value redraws the card.
    private static func readout(account: String?, key: String, at: Date, percent: Double,
                                resetsAt: Date?, now: Date) -> LiveMeterReadout {
        LiveMeterBoard.shared.dashboardReadout(account: account, window: key,
                                      reading: MeterReading(at: at, percent: percent, resetsAt: resetsAt),
                                      now: now)
    }

    private func fixedColumn(_ entry: AccountSeries, title: String, key: String,
                             duration: TimeInterval,
                             window: PaceSeriesPrep.Fixed, now: Date,
                             newestAnyAccountAt: Date?, typicalPollGap: TimeInterval?) -> Column {
        let latest = window.latest
        let readout = latest.map {
            Self.readout(account: entry.accountId, key: key, at: $0.sampledAt, percent: $0.usedPercentage,
                         resetsAt: $0.resetsAt, now: now)
        }
        return Column(
            id: Self.columnID(entry.accountId, key),
            accountId: entry.accountId, windowKey: key,
            title: Self.decorate(title, with: entry.label), duration: duration,
            usedPct: readout?.percent ?? latest?.usedPercentage,
            readout: readout,
            readingAt: readout?.reading.at ?? latest?.sampledAt, newestAnyAccountAt: newestAnyAccountAt,
            typicalPollGap: typicalPollGap,
            resetsAt: latest?.resetsAt,
            recentBurn: window.recentBurn,
            baseChart: window.baseChart,
            isActive: false, isActiveAccount: isActiveAccount(entry),
            severity: nil, isScoped: false,
            resetUses: window.resetUses, resetUsedAt: window.resetUsedAt)
    }

    // MARK: - Engine refresh

    /// Re-ask the engine for every window's answers — fixed and scoped in one
    /// pass. Powers the overlay (selected model), the status/burn chips, and the
    /// outlook caption. Runs OFF the main actor (awaiting the `@ModelActor`
    /// engine from `@MainActor` would otherwise resume the heavy forecast fit
    /// inline on the main thread).
    /// Coalesces the burst.
    ///
    /// Launch ran a full projection pass five times in five seconds — 9180 ms,
    /// 2419, 1824, 4407, 187 — for one unchanged answer. There is a
    /// `pacerEngineDidRecompute` per engine and there are three of them
    /// (all-accounts plus each account), the window key changes again as the
    /// series finish loading, and every one of those re-asked *every* window of
    /// *every* account. Only the last pass could have been the one that
    /// mattered.
    ///
    /// A debounce alone did not fix it, which is the interesting part: the
    /// passes were not simultaneous, they were *serialized behind the engine's
    /// 15-second launch refit* and all completed in the same second. Cancelling
    /// the waiting wrapper does not help either — `askEngine` is a detached
    /// task, so the work it started keeps going. So the gate is on starting a
    /// pass at all: one in flight, at most one queued behind it.
    @State private var projectionTask: Task<Void, Never>?
    @State private var isRefreshingProjections = false
    @State private var projectionRefreshPending = false

    private func scheduleProjectionRefresh() {
        projectionTask?.cancel()
        projectionTask = Task { @MainActor in
            // Long enough to swallow a burst that arrives while the engine is
            // idle, short enough that a single recompute still lands before
            // anyone reads the card.
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            await runProjectionRefresh()
        }
    }

    /// At most one pass in flight; anything asked for while one is running
    /// becomes a single trailing re-run, so the card still ends on fresh
    /// answers without recomputing them once per notification.
    private func runProjectionRefresh() async {
        if isRefreshingProjections {
            projectionRefreshPending = true
            return
        }
        isRefreshingProjections = true
        repeat {
            projectionRefreshPending = false
            await refreshProjections()
        } while projectionRefreshPending
        isRefreshingProjections = false
    }

    private func refreshProjections() async {
        guard let engines else { return }
        let started = Date()
        // One ask per account, against that account's own fit. Keys are the
        // composite column ids, so two accounts' 5-hour answers cannot
        // overwrite each other.
        // Only the windows a column is drawn for: an account whose latest poll
        // has no 5-hour window (a verified Ultra one) gets no 5-hour column,
        // and asking the engine for one anyway was a forecast for nothing
        // (#366).
        let plan: [(accountId: String?, fixed: [RateLimitWindowKind], scoped: [String])] =
            zip(series, preparedSeries()).map { entry, p in
                (entry.accountId,
                 RateLimitWindowKind.allCases.filter { !(p.hasNoFiveHourWindow && $0 == .fiveHour) },
                 p.scoped.map(\.row.identity))
            }
        // The live values the columns show, so every forecast starts where
        // the number on screen is (#318). Taken here, on the main actor,
        // and handed to the ask as values.
        let liveByAccount: [String: [String: LiveMeterValue]] = Dictionary(
            uniqueKeysWithValues: plan.compactMap { entry in
                entry.accountId.map { ($0, LiveMeterBoard.shared.dashboardValues[$0] ?? [:]) }
            })
        var nextSelected: [String: WindowProjection] = [:]
        var nextOutlooks: [String: UsageIntelligenceEngine.BurnOutlook] = [:]
        var nextEnds: [String: Estimate] = [:]
        var noLine: [String: String] = [:]

        for entry in plan {
            let engine = engines.engine(forAccount: entry.accountId)
            let account = entry.accountId
            let fixed = entry.fixed
            let scoped = entry.scoped
            let live = account.flatMap { liveByAccount[$0] } ?? [:]
            let computed = await askEngine {
                () -> ([String: WindowProjection],
                       [String: UsageIntelligenceEngine.BurnOutlook],
                       [String: Estimate],
                       [String: String]) in
                var sel: [String: WindowProjection] = [:]
                var out: [String: UsageIntelligenceEngine.BurnOutlook] = [:]
                var ends: [String: Estimate] = [:]
                var why: [String: String] = [:]
                let fittedAt = await engine.fittedAt()
                func absorb(key: String, outlook: UsageIntelligenceEngine.BurnOutlook?,
                            end: Estimate, list: [BurnTrajectory.ScoredTrajectory]) {
                    let id = Self.columnID(account, key)
                    if let outlook { out[id] = outlook }
                    ends[id] = end
                    if let chosen = list.first(where: { $0.isSelected }) ?? list.first(where: \.canProject) {
                        sel[id] = WindowProjection(trajectory: chosen.trajectory)
                    } else {
                        // Why this column has no line (#308): the engine hasn't
                        // fitted yet, there is no live cycle to fit, or every
                        // model declined it.
                        why[id] = fittedAt == nil ? "engine not fitted yet"
                            : list.isEmpty ? "no live cycle to fit"
                            : "no model can project (\(list.first?.unavailableReason ?? "?"))"
                    }
                }
                for window in fixed {
                    let v = live[window.rawValue]
                    absorb(key: window.rawValue,
                           outlook: await engine.burnOutlook(window: window, live: v),
                           end: await engine.ask(.rateLimitOutlook(window), live: v),
                           list: await engine.rateLimitTrajectories(window: window, live: v))
                }
                for id in scoped {
                    let v = live[id]
                    absorb(key: id,
                           outlook: await engine.burnOutlook(windowKey: id, live: v),
                           end: await engine.ask(.scopedOutlook(id), live: v),
                           list: await engine.rateLimitTrajectories(windowKey: id, live: v))
                }
                if let fittedAt { why["fit|\(account ?? "")"] = "\(Int(Date().timeIntervalSince(fittedAt)))s" }
                return (sel, out, ends, why)
            }
            nextSelected.merge(computed.0) { _, new in new }
            nextOutlooks.merge(computed.1) { _, new in new }
            nextEnds.merge(computed.2) { _, new in new }
            noLine.merge(computed.3) { _, new in new }
        }

        projections = nextSelected
        outlooks = nextOutlooks
        endEstimates = nextEnds
        Log.write("PaceChartCard",
                  "projections for \(nextEnds.count) window(s) across \(plan.count) account(s) in "
                    + "\(Int(Date().timeIntervalSince(started) * 1000))ms")
        // Attribute every column drawn without a forecast line (#308): the
        // engine's reason, or a projection the column withholds because its
        // reading is stale (`ReadingFreshness`, the rule PaceColumn applies).
        // The fit ages say how old the answers are.
        let now = Date()
        var missing: [String] = []
        for col in columns(now: now) {
            let tag = "\(col.windowKey.prefix(12))·\(col.accountId.map { String($0.suffix(4)) } ?? "-")"
            if nextSelected[col.id] == nil {
                missing.append("\(tag): \(noLine[col.id] ?? "no projection")")
            } else if ReadingFreshness.isStale(readingAt: col.readingAt, newestAnyAccountAt: col.newestAnyAccountAt,
                                               typicalGap: col.typicalPollGap) {
                missing.append("\(tag): reading stale, line withheld")
            }
        }
        if !missing.isEmpty {
            let ages = noLine.filter { $0.key.hasPrefix("fit|") }
                .map { "\($0.key.dropFirst(4).suffix(4)):\($0.value)" }.sorted().joined(separator: ",")
            Log.write("PaceChartCard", "no line: " + missing.joined(separator: " | ") + " [fit age \(ages)]")
        }
    }

    // MARK: - Body

    var body: some View {
        // Filled in after the card is on screen and read inside `PacerCard`'s
        // stored closure, so read here too (#140; AGENTS.md, "SwiftUI state
        // and data flow"). `minute` is the clock.
        let _ = (projections, outlooks, endEstimates, isLoading, minute)
        let t0 = Date()
        let now = Date()
        let cols = columns(now: now)
        let buildMs = Int(Date().timeIntervalSince(t0) * 1000)
        drawStats.noteBody(buildMs)
        // Assembly only, now: the reduction is built off the main actor, so
        // anything over 50 ms here is a regression (or the first-frame
        // fallback, which logs its own line).
        if buildMs >= 50 {
            let points = series.reduce(0) { $0 + $1.fixed.count + $1.scoped.count }
            Log.write("PaceChartCard",
                      "body build \(buildMs)ms for \(points) point(s)"
                        + " → \(cols.map { $0.baseChart?.points.count ?? 0 }) plotted")
        }
        // Stable key so `.task(id:)` re-runs the engine ask when the window set
        // changes (a scoped window appears / disappears, or an account joins).
        let windowKey = cols.map(\.id).joined(separator: ",")
        let hasScoped = cols.contains { $0.isScoped }
        // The live numbers on screen: when one moves a whole point, the
        // forecasts are re-asked from it (debounced with the engine's own
        // refits). Not on each tenth: that moves every scan cycle while
        // busy, and the chart already re-anchors the drawn forecast on the
        // tip, so a tenth changes nothing the asks would.
        //
        // Keyed on the whole number shown, estimate or reading alike. Keyed
        // on the live value alone, as it was, the key changed twice on every
        // poll without the number moving: a new reading sets aside the
        // estimate built on the previous one (its entry left the key), and
        // the live meter's rebuild on the new reading put it back. That was
        // one forecast pass for all twelve windows per poll, ~110 an hour,
        // each a redraw of the card (#367).
        let liveKey = cols.compactMap { c in c.readout.map { "\(c.id)=\(Int($0.wholePercent))" } }
            .joined(separator: ",")

        // The "via oauth · just now" freshness chip lives in the page header
        // (`RateLimitSourceChip` in DashboardView) — it describes the whole
        // dashboard's data feed, not this card alone.
        return PacerCard("Rate-limit pace") {
            if isLoading && !hasAnyReading {
                loadingState
            } else if !hasAnyReading {
                emptyState
            } else {
                // One container for every count (#161). Exactly the fixed
                // pair stays the original two columns with a rule between;
                // more than two windows go into the balanced, width-aware
                // grid (4→2+2, 5→3+2, 6→3+3, dropping columns as the pane
                // narrows); several accounts get one header each, then that
                // account's windows.
                //
                // Not `if`/`else` between an `HStack`, a grid and a `VStack`
                // of grids, as it was: each branch was a different identity,
                // so a scoped window appearing or a second account's first
                // reading rebuilt every column, dropping its hover and closing
                // an open share popover. `PaceCardColumns` keys each column by
                // its id in one `ForEach` and changes only the arrangement.
                //
                // The header says everything account-level once. It said
                // itself three times before: the name in every eyebrow,
                // "signed in" on every column, "last read 8m ago" on every
                // column. Those are facts about the *login*, not the window,
                // and repeating them per column is what made the card read as
                // noise. The window keeps only what differs: its name, and
                // when it resets.
                let groups = accountGroups(cols)
                PaceCardColumns(accounts: groups.map { (id: $0.id, columns: $0.columns) }) { account in
                    if let group = groups.first(where: { $0.id == account }) {
                        accountHeader(group)
                    }
                } cell: { col, arrangement in
                    column(col, grouped: arrangement == .grouped)
                }
                .modifier(RememberedHeight(scope: scope.accountId))
            }
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                if let limitOwnerNote {
                    Text(limitOwnerNote)
                }
                // While loading, the footnote the loaded card will have — it is
                // a line tall, and appearing with the charts it was the last
                // 13 pt the remembered loading height could not cover.
                if hasScoped || (!hasAnyReading && RememberedHeight.lastHadScoped(scope: scope.accountId)) {
                    Text("Per-model windows Anthropic reports for this account, forecast the same way as the 5-hour and 7-day pace — projected fill, time-to-limit, and calibrated bands. A dot marks the window currently in effect. Tap any window to compare every forecast model.")
                }
            }
        }
        // Reload the 8-day series when a NEW rate-limit sample lands, not on
        // every context change. Any account's poll is a write, and an account
        // with several tokens writes every few seconds, so `reload` fetches
        // only the accounts that were written and these are spaced out (#239). `.task(id:)` also fires once on appear, which seeds them.
        // Recomputed with the reload signal rather than inside `reload`, so a
        // machine that *becomes* parallel — the second account's first usage of
        // the day — flips `scopeKey` and pulls the other account's columns in.
        .task(id: reloadSignal) {
            // A newer write cancels this wait and starts its own, against the
            // same anchor; see `reloadSpacing`.
            if let last = lastReloadStartedAt {
                let wait = Self.reloadSpacing - Date().timeIntervalSince(last)
                if wait > 0 {
                    try? await Task.sleep(for: .seconds(wait))
                    if Task.isCancelled { return }
                }
            }
            lastReloadStartedAt = Date()
            await reload()
        }
        .onChange(of: hasScoped) { _, scoped in
            if hasAnyReading { RememberedHeight.storeHadScoped(scoped, scope: scope.accountId) }
        }
        // A scope change invalidates everything loaded. The card is *not*
        // rebuilt by identity for this — doing that threw away its measured
        // grid width and re-laid the columns out lopsided — so it clears its
        // own state instead.
        //
        // Keyed on the **picked** scope, not just the resolved one. They are
        // not the same thing and the difference is exactly the case this card
        // gets wrong: with work active, "scoped to work" and "all accounts"
        // both resolve `limitAccountId` to work, so switching between them
        // changed nothing and the card kept showing three columns where it
        // should have shown six.
        //
        // Only a scope the *user* picked clears first — what is on screen is
        // then another account's, and must not linger under the new label. A
        // change that merely adds or drops an account (a second login's first
        // reading) keeps the charts up and swaps them when the load lands:
        // `reload` reuses entries by account id, so nothing drawn is wrong.
        .onChange(of: scopeKey) { old, key in
            guard key != loadedScopeKey else { return }
            if Self.pickedPart(of: old) != Self.pickedPart(of: key) {
                series = []
                seriesGeneration &+= 1
                prepared = Prepared(generation: seriesGeneration, series: [])
            }
            Task { await reload() }
        }
        // Awaited directly, not scheduled: this is the path that first fills
        // the card, it fires once per window-set change, and handing it to the
        // debounced scheduler left the chips and the dashed forecast line
        // missing from anything that captures at a fixed settle. The burst
        // worth collapsing is the notification path below.
        .task(id: windowKey) { await runProjectionRefresh() }
        // Any account write, gated (#428): a rename, a plan, the signed-in
        // login, a new account. In a child, so a write re-runs its body and
        // not this one; also once on appear, which costs a few rows.
        .background { AccountsReader(onRead: accountsDidRead) }
        .onReceive(ViewRefreshGate.shared.engineRecomputes) { _ in
            scheduleProjectionRefresh()
        }
        .onChange(of: liveKey) { _, _ in scheduleProjectionRefresh() }
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(60))
                // Held while every display sleeps (#407): on wake, one tick.
                await ViewRefreshGate.shared.untilAwake()
                if Task.isCancelled { break }
                await tick()
            }
        }
    }

    /// Remembers how tall the loaded charts were, per picked scope, across
    /// launches — the loading state's height on the next cold start.
    ///
    /// On a cold launch there is nothing in memory to draw from (a tab switch
    /// is covered by `PaceSeriesCache`), so the card has to show *something*
    /// for the half-second the history takes to load. A short spinner row was
    /// honest but made the whole page jump when the charts replaced it. Sizing
    /// it to the last real height is the usual answer: the space is right
    /// nearly always, and when the column set did change it is off by a row
    /// rather than by the whole card. Written only when the height changes.
    struct RememberedHeight: ViewModifier {
        let scope: String?
        private static let key = "PaceChartCard.rememberedHeight"

        private static let scopedKey = "PaceChartCard.rememberedHadScoped"

        static func lastHadScoped(scope: String?) -> Bool {
            (UserDefaults.standard.dictionary(forKey: scopedKey)?[scope ?? "all"] as? Bool) ?? false
        }

        static func storeHadScoped(_ value: Bool, scope: String?) {
            var all = UserDefaults.standard.dictionary(forKey: scopedKey) ?? [:]
            all[scope ?? "all"] = value
            UserDefaults.standard.set(all, forKey: scopedKey)
        }

        static func last(scope: String?) -> CGFloat? {
            (UserDefaults.standard.dictionary(forKey: key)?[scope ?? "all"] as? Double)
                .map { CGFloat($0) }
        }

        func body(content: Content) -> some View {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height.rounded() } action: { height in
                guard height > 0, Self.last(scope: scope) != height else { return }
                var all = UserDefaults.standard.dictionary(forKey: Self.key) ?? [:]
                all[scope ?? "all"] = Double(height)
                UserDefaults.standard.set(all, forKey: Self.key)
            }
        }
    }

    /// One account's windows, in the order `columns(now:)` emitted them.
    struct AccountGroup: Identifiable {
        let id: String
        let label: String?
        /// The plan and the turn count that used to live in a separate
        /// "Accounts" card above this one. That card listed each account's
        /// name, plan, age and 5h/7d percentages — and the percentages were
        /// the very numbers drawn underneath here, at a fraction of the
        /// detail. Two cards, one subject, the same figures twice. Folding
        /// the identity into the header this card already draws leaves one
        /// place to look.
        let plan: String?
        let usageSummary: String?
        let isActiveAccount: Bool
        let readingAt: Date?
        let newestAnyAccountAt: Date?
        let typicalPollGap: TimeInterval?
        /// The newest limit reset the account's readings show it used
        /// (#594), for the header's count: one read before it is a reset
        /// too many.
        let resetUsedAt: Date?
        var columns: [Column]
    }

    /// Groups the columns by account, preserving order. `columns(now:)` already
    /// emits each account's windows together — this only finds the boundaries.
    private func accountGroups(_ cols: [Column]) -> [AccountGroup] {
        var out: [AccountGroup] = []
        let preps = preparedSeries()
        for col in cols {
            let key = col.accountId ?? ""
            if out.last?.id == key {
                out[out.count - 1].columns.append(col)
            } else {
                let prep = zip(series, preps).first { $0.0.id == key }?.1
                out.append(AccountGroup(
                    id: key, label: accountLabel(col.accountId),
                    plan: account(col.accountId)?.planLabel,
                    usageSummary: usageSummary(col.accountId),
                    isActiveAccount: col.isActiveAccount,
                    readingAt: col.readingAt,
                    newestAnyAccountAt: col.newestAnyAccountAt,
                    typicalPollGap: col.typicalPollGap,
                    resetUsedAt: prep?.latestOwnResetUseAt,
                    columns: [col]))
            }
        }
        return out
    }

    private func account(_ id: String?) -> AccountHeading? {
        guard let id else { return nil }
        return accounts.first { $0.id == id }
    }

    /// "12,431 turns · 3 Jun – 9 Sep" — the same line the Accounts card drew.
    private func usageSummary(_ id: String?) -> String? {
        guard let id,
              let t = accountTotals.dashboardTotals.first(where: { $0.accountId == id }),
              t.turns > 0
        else { return nil }
        var parts = ["\(t.turns.formatted()) turns"]
        if let first = t.firstTurnAt, let last = t.lastTurnAt {
            parts.append(Calendar.current.isDate(first, inSameDayAs: last)
                ? Self.dayMonth(last)
                : "\(Self.dayMonth(first)) – \(Self.dayMonth(last))")
        }
        return parts.joined(separator: " · ")
    }

    private static let dayMonthFormatter: DateFormatter = {
        let f = DateFormatter()
        f.locale = .autoupdatingCurrent
        f.setLocalizedDateFormatFromTemplate("d MMM")
        return f
    }()

    private static func dayMonth(_ date: Date) -> String {
        dayMonthFormatter.string(from: date)
    }

    private func accountLabel(_ id: String?) -> String? {
        guard let id else { return nil }
        return accounts.first { $0.id == id }?.shortLabel
    }

    /// Account identity and whether Claude Code is on it, said once for the
    /// whole group. How fresh its numbers are is under each number.
    @ViewBuilder
    private func accountHeader(_ group: AccountGroup) -> some View {
        HStack(spacing: 8) {
            Text(group.label ?? "Account")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
            if let plan = group.plan {
                Chip(text: plan, tint: .secondary, size: .compact)
            }
            if group.isActiveAccount {
                Chip(text: "signed in", tint: .green, size: .compact)
                    .help("Claude Code is using this account right now — these "
                          + "are the numbers your terminal reports.")
            }
            AccountLimitResetsChip(accountId: group.id, usedAt: group.resetUsedAt)
            AccountClientChipsView(accountId: group.id)
            if let usage = group.usageSummary {
                Text(usage)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
            if let at = group.readingAt {
                AccountAuthPause(
                    accountId: group.id, readingAt: at,
                    lastTurnAt: accountTotals.dashboardTotals.first { $0.accountId == group.id }?.lastTurnAt)
            }
            Spacer(minLength: 0)
        }
    }

    private func column(_ col: Column, grouped: Bool = false) -> PaceColumn {
        PaceColumn(
            column: col,
            projection: projections[col.id],
            outlook: outlooks[col.id],
            endEstimate: endEstimates[col.id],
            onCompare: onCompare,
            groupedUnderAccountHeader: grouped)
    }

    /// Shown only while the first full-window fetch for an account is in
    /// flight. Terse on purpose: the alternative is the cold-start empty
    /// state, which says "waiting for the first reading" and would be a
    /// straight-up lie about an account with four months of history.
    private var loadingState: some View {
        HStack(spacing: 10) {
            ProgressView().pacerDenseControl()
            Text("Loading history…")
                .font(.subheadline)
                .foregroundStyle(.secondary)
        }
        // As tall as the charts were last time, so their arrival fills the
        // space instead of pushing every card below down — ~550 pt on a
        // three-account dashboard, on every launch. See `RememberedHeight`.
        .frame(maxWidth: .infinity,
               minHeight: RememberedHeight.last(scope: scope.accountId) ?? 110,
               alignment: .center)
    }

    private var emptyState: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "antenna.radiowaves.left.and.right")
                .font(.title3)
                .foregroundStyle(.tint)
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 4) {
                Text("Waiting for the first rate-limit reading")
                    .font(.body.weight(.medium))
                Text("Pacer checks Anthropic every 5 minutes. If you're signed into Claude Code, the 5-hour and 7-day pace will appear within about 5 minutes.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
        }
        .frame(minHeight: 96, alignment: .topLeading)
    }
}

/// One window's column — the reusable per-window renderer for the fixed 5h/7d
/// blocks AND every scoped per-model window. Renders the title, hero used%/
/// pace% line, status + burn chips, the shared `PaceChartView`, and the outlook
/// caption. The view itself is in PacerUI so the widget extension renders the
/// same chart pixel-for-pixel.
/// "auth paused" when the account's token expired while it was idle (#198),
/// else nothing: how old the readings are is the caption under each number
/// (#318), and saying it here as well put the same age on screen three times.
/// Its own view so its own body reads the token pool and the minute: a pause
/// begins with nothing written to the store.
private struct AccountAuthPause: View {
    let accountId: String
    let readingAt: Date
    let lastTurnAt: Date?

    var body: some View {
        // The shared minute schedule, held while every display sleeps (#428).
        PacerMinuteTimeline { now in
            // The pool's gated copy (#505): the poller republishes it on
            // every poll.
            if TokenPoolStatus.dashboard.isAuthPaused(
                account: accountId, lastReadingAt: readingAt,
                lastActivityAt: lastTurnAt, now: now) {
                Text(AuthPause.label)
                    .font(.system(size: 10))
                    .foregroundStyle(.orange)
                    .help(AuthPause.reason)
            }
        }
    }
}

/// The account's limit resets (#594), in its header: "2 limit resets", each
/// kind and when it lapses on hover. Nothing unless a status has been read
/// for the account and holds a reset that can still be used, which needs the
/// read switched on (`LimitResetsProbe`): until then no header changes.
///
/// Its own view so its own body reads `LimitResetStatusBoard`: a new status
/// redraws this and not the whole card. On the shared minute schedule, so a
/// reset that lapses leaves on time.
private struct AccountLimitResetsChip: View {
    let accountId: String
    /// The newest limit reset the account's readings show it used. A status
    /// read before that still counts the one it used, so it is not shown:
    /// the next read, at most six hours on, has the count again.
    let usedAt: Date?

    var body: some View {
        if let status = LimitResetStatusBoard.shared.dashboardStatuses[accountId],
           status.wasRead(after: usedAt) {
            PacerMinuteTimeline { now in
                PacerLimitResetsChip(status: status, now: now)
            }
        }
    }
}

/// The other clients active on one account (#245), in the account's header.
/// Its own view so its own body reads `AccountClientsMonitor`: a Desktop
/// starting a session, or its 30 minutes running out, redraws this and not
/// the whole card.
private struct AccountClientChipsView: View {
    let accountId: String

    var body: some View {
        PacerClientChips(PacerClientChip.others(AccountClientsMonitor.shared.active(on: accountId)))
    }
}

private struct PaceColumn: View {
    let column: PaceChartCard.Column
    /// Forecast trajectory for this window (nil when unavailable). Drawn only on
    /// the live dashboard chart — deliberately not on the shared image.
    var projection: PaceChartCard.WindowProjection?
    /// Engine burn outlook (crossing range + cycle frequency facts) and the
    /// projected end-of-window estimate, for the outlook caption.
    var outlook: UsageIntelligenceEngine.BurnOutlook?
    var endEstimate: Estimate?
    /// Opens the compare-models modal (threaded from the dashboard's
    /// modal-navigation root), keyed by this window's key / identity.
    var onCompare: ((String, String?) -> Void)?

    /// True when an account header above this column already carries the
    /// account's name, its signed-in state and its freshness. The column then
    /// shows only what varies between windows.
    var groupedUnderAccountHeader = false

    /// Share affordance state. `hovering` reveals the share button only while
    /// the cursor is over the column (Linear/Things idiom); `sharing` drives the
    /// preview popover.
    @State private var hovering = false
    @State private var sharing = false

    /// True when this account has stopped being read while others carry on.
    ///
    /// The number stays on screen — it is the last thing Pacer actually knew,
    /// and hiding it would be worse — but everything that asserts something
    /// about *now* is withdrawn: the pace verdict, the projection, and the
    /// "on pace / behind" reading of the chart.
    ///
    /// Measured against the freshest reading of any account, in this account's
    /// own poll gaps (`ReadingFreshness`): relative, because the cadence
    /// differs between the active lane and the rest and changes with activity.
    private var isStale: Bool {
        ReadingFreshness.isStale(readingAt: column.readingAt,
                                 newestAnyAccountAt: column.newestAnyAccountAt,
                                 typicalGap: column.typicalPollGap)
    }

    private var windowKey: String { column.windowKey }
    /// "5-HOUR · ERIC" collapses to "5-HOUR" once a header names the account.
    private var title: String {
        guard groupedUnderAccountHeader else { return column.title }
        guard let cut = column.title.range(of: " · ") else { return column.title }
        return String(column.title[..<cut.lowerBound])
    }
    private var duration: TimeInterval { column.duration }

    /// Display-cycle for this column. nil only when there's no reading or the
    /// reading has no `resetsAt`. Otherwise resolves the active-or-awaiting
    /// bracket for everything in the column body.
    private var cycle: DisplayCycle? {
        guard let resets = column.resetsAt else { return nil }
        return DisplayCycle.resolve(resetsAt: resets, duration: duration)
    }

    /// Used % when we have a fresh reading but the server anchored no reset to
    /// it — the window is idle (0% used until the first message of a window
    /// starts the clock). `nil` when there's no reading at all (the genuine
    /// "still collecting the first reading" state). See #100.
    private var idleUsedPct: Double? {
        guard column.resetsAt == nil, let used = column.usedPct else { return nil }
        return used
    }

    /// `baseChart` plus the forecast overlay — used only by the live dashboard
    /// chart. `baseChart` itself stays projection-free so the shared image is
    /// unchanged.
    private func liveChartData(base: PaceChartView.Data?) -> PaceChartView.Data? {
        guard let base else { return nil }
        // A ring where a limit reset was used (#594). Readings, so it stays
        // on a stale column too; layered here so the shared image, which
        // draws `baseChart`, is as it was.
        let marked = base.withResetUses(column.resetUses)
        // A forecast extrapolates from *now*, and a stale column's "now" is
        // whenever the account was last read. Drawing the dashed line anyway
        // projects from a point that has already moved.
        guard !isStale else { return marked }
        // The live meter's dotted stretch past the last reading (#318).
        // `base` itself stays readings-only for the shared image.
        let withLive = column.readout.map { marked.withLive($0, now: marked.points.last?.time ?? Date()) } ?? marked
        guard let projection else { return withLive }
        // Re-anchor the forecast onto the line's tip (the live value, else
        // the reading) so the dashed line continues it without a step.
        guard let tail = withLive.tip else { return withLive }
        let rebased = projection.trajectory.reanchored(toTime: tail.time, value: tail.value)
        let pts = rebased.points.map { PaceChartView.Data.Point(time: $0.at, value: $0.usedPercentage) }
        // At/over the cap the trajectory collapses to its origin — fall back to
        // the projection-free chart.
        guard pts.count >= 2 else { return withLive }
        return withLive.withProjection(pts, crossesFullAt: rebased.crossesFullAt,
                                       claimed: outlook?.willHitLimitBeforeReset ?? false)
    }

    var body: some View {
        // Presentation state, read here so setting it redraws this view and
        // what it presents opens at once. Passed only as a binding, nothing
        // read it: the collections sheet opened only after an unrelated
        // redraw, seconds later (#140; AGENTS.md, "SwiftUI state and data flow").
        let _ = sharing
        // Resolve the chart data ONCE per body pass. `base` stays
        // projection-free (share-image parity); `live` layers the forecast.
        let base = column.baseChart
        let live = liveChartData(base: base)
        return VStack(alignment: .leading, spacing: 8) {
            header(chartData: base)
            VStack(alignment: .leading, spacing: 0) {
                heroLine
                readCaption
            }
            chipRow
            chartSlot(live: live)
            outlookLines
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onHover { hovering = $0 }
    }

    /// Status + burn chips under the hero numbers — the at-a-glance verdict row.
    ///
    /// Always a chip's height, chips or not. A column goes stale and fresh on
    /// its own — `cswap` idles an account, the poller reads it again — and the
    /// row used to collapse to nothing while stale, so a fresh reading landing
    /// grew that row of columns by 25 pt and pushed everything below it down,
    /// while the user was just looking at the dashboard.
    private var chipRow: some View {
        ZStack(alignment: .leading) {
            Chip(text: "·", systemImage: "circle", tint: .clear, size: .compact)
                .hidden()
                .accessibilityHidden(true)
            chipRowContent
        }
    }

    @ViewBuilder
    private var chipRowContent: some View {
        // Every chip here is a claim about the present — "+16%/hr", "limit in
        // 40 min". A stale reading cannot support any of them: the account may
        // have been sitting untouched since, or may have been hammered by
        // whatever `cswap` switched *to*. The caption says when the number is
        // from; that is the only honest claim left.
        //
        // "limit reset used" is not one of those: it is a reading, of the
        // moment the meter fell, and stays beside the ring it names.
        if let cycle, !cycle.isAwaiting {
            HStack(spacing: 6) {
                if !isStale, let used = column.usedPct {
                    // Moving: the burn rate and the forecast. Idle: the
                    // forecast only ("holds until reset"), and at 0% nothing
                    // (`RecentBurn.chipRow`).
                    let row = RecentBurn.chipRow(percentPerHour: column.recentBurn, shownPercent: used)
                    burnRateChip(row.burn)
                    if row.showsForecast { forecastChipView }
                }
                if let usedAt = column.resetUsedAt {
                    PacerLimitResetUsedChip(at: usedAt)
                }
            }
        }
    }

    /// How fast the window is moving now, grey, so the forecast chip beside
    /// it is the one that carries a colour (#318). It replaced the "behind" /
    /// "on pace" / "danger" badges, which said again what the number's
    /// colour, the "/ 68%" pace mark and the chart already show.
    @ViewBuilder
    private func burnRateChip(_ text: String?) -> some View {
        if let text {
            Chip(text: text, systemImage: "arrow.up.right", tint: .secondary, size: .compact)
                .fixedSize()
                .help("Over the last 30 minutes of readings.")
        }
    }

    /// Where the window ends up (`ForecastChip`): the colour is that outcome,
    /// how sure the forecast is goes in the words and the hover. Built on
    /// the shared minute schedule, so "limit in 40 min" counts down with the
    /// ages beside it.
    @ViewBuilder
    private var forecastChipView: some View {
        if let used = column.usedPct, let outlook {
            PacerMinuteTimeline { now in
                if let chip = ForecastChip.make(outlook: outlook, endEstimate: endEstimate,
                                                duration: duration, usedPct: used, now: now) {
                    Chip(text: chip.text, tint: IntelligenceFormatting.color(chip.tint), size: .compact)
                        .fixedSize()
                        .help(chip.help)
                }
            }
        }
    }

    /// One muted line of the user's own history with this window
    /// ("topped 90% in 3 of 73 cycles · hit the limit 1×").
    ///
    /// The line is held open (blank) until the engine's outlook lands, and
    /// stays blank if it brings no history to state. It used to appear only
    /// with the outlook, a few seconds after the chart — one line per row of
    /// columns, so on a three-account dashboard the card grew 42 pt and pushed
    /// everything below it down on every launch and every return to the tab.
    @ViewBuilder
    private var outlookLines: some View {
        if cycle?.isAwaiting == false {
            Text(outlook.flatMap(IntelligenceFormatting.frequencyLine) ?? " ")
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    /// "Compare models" — opens the all-models projection modal. Hover-revealed
    /// (the Linear/Things idiom).
    @ViewBuilder
    private func compareButton(chartData: PaceChartView.Data?) -> some View {
        if let onCompare, cycle?.isAwaiting == false, chartData != nil, projection != nil {
            Button { onCompare(windowKey, column.accountId) } label: {
                Image(systemName: "chart.xyaxis.line")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Compare every forecast model's projection and its accuracy on your cycles")
            .opacity(hovering || sharing ? 1 : 0)
        }
    }

    /// Everything the share sheet needs to render and name this window's chart
    /// as an image — built from the same resolved values the live chart draws.
    private func sharePayload(chartData: PaceChartView.Data?) -> PaceSharePayload? {
        // The shared image is the readings, number included: an estimate
        // has no place in a picture that leaves the app.
        guard let chartData,
              let cycle, !cycle.isAwaiting,
              let used = column.readout?.reading.percent ?? column.usedPct, let resets = column.resetsAt
        else { return nil }
        let windowName: String
        let slug: String
        if column.isScoped {
            windowName = title
            slug = title.lowercased()
                .replacingOccurrences(of: " ", with: "-")
                .filter { $0.isLetter || $0.isNumber || $0 == "-" }
        } else {
            windowName = duration <= 6 * 3600 ? "5-Hour" : "7-Day"
            slug = duration <= 6 * 3600 ? "5-hour" : "7-day"
        }
        return PaceSharePayload(
            title: "\(windowName) Usage Pace",
            data: chartData,
            duration: duration,
            resetsAt: resets,
            usedPct: used,
            paceEndPct: cycle.paceFraction * 100,
            fileName: "pacer-\(slug.isEmpty ? "window" : slug)-pace.png")
    }

    private var shareChart: AnalyticsEvent.ShareChart {
        column.isScoped ? .scoped : (duration <= 6 * 3600 ? .fiveHour : .sevenDay)
    }

    /// Hover-revealed share button + its preview popover.
    @ViewBuilder
    private func shareButton(chartData: PaceChartView.Data?) -> some View {
        if let payload = sharePayload(chartData: chartData) {
            Button { sharing = true } label: {
                Image(systemName: "square.and.arrow.up")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Share this chart as an image")
            .opacity(hovering || sharing ? 1 : 0)
            // Visible = the user hovered the card; once a day per chart kind.
            .onChange(of: hovering) { _, nowHovering in
                if nowHovering { ChartShareShownGate.report(shareChart) }
            }
            .popover(isPresented: $sharing, arrowEdge: .bottom) {
                ChartShareSheet(
                    fileName: payload.fileName,
                    chart: shareChart,
                    makeCard: { scheme in AnyView(PaceShareCard(payload: payload, scheme: scheme)) }
                )
                .onAppear { Analytics.capture(.detailOpened(.chartShare)) }
            }
        }
    }

    /// Renders the chart for an active cycle or a textual placeholder when
    /// awaiting / idle / collecting. Same vertical footprint either way so the
    /// grid's equal-height rows stay stable.
    @ViewBuilder
    private func chartSlot(live: PaceChartView.Data?) -> some View {
        if cycle?.isAwaiting == true {
            placeholderSlot(
                title: "Awaiting first sample of new cycle",
                detail: "Pacer will plot the new cycle once a fresh sample arrives.")
        } else if let live {
            PaceChartView(data: live, style: .detailed)
                .frame(height: 96)
        } else if idleUsedPct != nil {
            placeholderSlot(
                title: "No usage in this window yet",
                detail: "The window starts when you next use Claude.")
        } else {
            // No reading at all — an account seen before its first poll
            // (#241) — says so, the same words as the menu and the widget.
            Text(column.usedPct == nil ? "no reading yet" : "collecting…")
                .font(.system(size: 11))
                .foregroundStyle(.tertiary)
                .frame(height: 96)
        }
    }

    private func placeholderSlot(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
            Text(detail)
                .font(.system(size: 11))
                .foregroundStyle(.tertiary)
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .frame(height: 96, alignment: .topLeading)
    }

    private func header(chartData: PaceChartView.Data?) -> some View {
        HStack(spacing: 8) {
            // Subtle "currently in effect" indicator for the active scoped
            // window — a small accent dot, no jargon label.
            if column.isActive {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Currently the active limit")
                    .help("Currently the active limit for this account")
            }
            Eyebrow(text: title)
            if column.isActiveAccount, !groupedUnderAccountHeader {
                Chip(text: "signed in", tint: .green, size: .compact)
                    .help("Claude Code is using this account right now — these are "
                          + "the numbers your terminal reports.")
            }
            if let severity = column.severity {
                Chip(text: severity.text, tint: severity.band.color, size: .compact)
            }
            Spacer(minLength: 8)
            compareButton(chartData: chartData)
            shareButton(chartData: chartData)
            caption
        }
    }

    @ViewBuilder
    private var caption: some View {
        if isStale {
            // The reset time is deliberately dropped: it came from the same
            // stale reading, and two facts of different ages side by side is
            // what made this confusing in the first place. When the reading
            // was taken is the caption under the number, in orange (#318).
            EmptyView()
        } else if let cycle, cycle.isAwaiting {
            Text("cycle reset · awaiting")
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
        } else if let resets = column.resetsAt {
            // One line, always. The caption is recomputed as time passes
            // ("resets in 4 days · Mon 5 AM" → "resets in 3 days 23 hr · …")
            // and in a column narrowed by a "critical" chip it wrapped to a
            // second line and back — the pace card grew and shrank by a line
            // while the dashboard sat idle, moving every card below. When the
            // whole caption does not fit, the absolute time alone does; the
            // full text stays on hover.
            let full = pacerResetCaption(resetsAt: resets, durationSeconds: duration)
            let parts = full.components(separatedBy: " · ")
            ViewThatFits(in: .horizontal) {
                Text(full).lineLimit(1)
                if parts.count > 1 {
                    Text("resets \(parts[parts.count - 1])").lineLimit(1)
                }
                Text(full).lineLimit(1).truncationMode(.tail)
            }
            .font(.system(size: 10))
            .foregroundStyle(.secondary)
            .help(full)
        } else if idleUsedPct != nil {
            Text("idle · no active window")
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
        } else {
            Text("resets unknown")
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
        }
    }

    /// What Anthropic last read, under the number, always (#318): "estimate
    /// · Anthropic read 50% 3m ago" under an estimate, "read 3m ago" under a
    /// reading. Orange once this account has stopped being read. Always a
    /// line's height, so a reading arriving never moves the card.
    @ViewBuilder
    private var readCaption: some View {
        Group {
            if let readout = column.readout, cycle?.isAwaiting != true {
                PacerMeterCaption(readout, help: isStale
                                  ? "This account is not being polled right now — Pacer can only "
                                    + "read the account that currently owns Claude Code's credentials."
                                  : nil)
                    .foregroundStyle(isStale ? .orange : .secondary)
            } else {
                Text(" ")
            }
        }
        .font(.system(size: 10))
        .lineLimit(1)
    }

    @ViewBuilder
    private var heroLine: some View {
        if let used = column.usedPct, let cycle, !cycle.isAwaiting {
            let paceEndPct = cycle.paceFraction * 100
            let band = PaceBand(usedPct: used, paceEndPct: paceEndPct)
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                // A reading whole, an estimate with its decimal (#318).
                // The hover, "read 42% 3m ago · estimate 42.6%", is about
                // the reading the caption below is about, on the same
                // schedule, so the two always say the same age.
                PacerMinuteTimeline { now in
                    PacerMeterValue(used, isEstimate: column.isEstimate, color: band.color)
                        .font(.system(size: 26, weight: .semibold, design: .rounded))
                        .help(column.readout.map { pacerMeterHelp($0, now: now) } ?? "")
                }
                Text("/")
                    .font(.system(size: 16))
                    .foregroundStyle(.tertiary)
                Text("\(SafeInt.value(paceEndPct, rounding: .toNearestOrAwayFromZero))%")
                    .font(.system(size: 16, weight: .medium, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        } else if let idle = idleUsedPct {
            // Idle window: show the real reading on its own — no pace target to
            // divide against (no cycle), so no "/ NN%".
            PacerMeterValue(idle, isEstimate: column.isEstimate, color: .secondary)
                .font(.system(size: 26, weight: .semibold, design: .rounded))
        } else {
            Text("--")
                .font(.system(size: 26, weight: .semibold, design: .rounded))
                .foregroundStyle(.tertiary)
        }
    }
}

/// Reads the pace card's accounts off the main actor whenever
/// `AccountList.dashboardGeneration` moves, and hands them up (#428).
///
/// A view of its own, drawing nothing, because reading the generation in a
/// `body` makes that body depend on it: in the card's, every poll (each one
/// rewrites its account's row) re-ran the whole card. Here it re-runs this. Newest read wins (`DashboardReadLedger`); a read is never
/// dropped just because a newer write arrived while it ran.
private struct AccountsReader: View {
    let onRead: ([AccountHeading]) -> Void

    @Environment(\.modelContext) private var modelContext
    /// Never read in `body`.
    @State private var reads = DashboardReadLedger<UInt64>()

    var body: some View {
        let generation = AccountList.shared.dashboardGeneration
        Color.clear
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .task(id: generation) {
                guard let ticket = reads.begin(generation) else { return }
                let container = modelContext.container
                // Nil: the fetch failed, so keep the accounts on screen. They
                // are one list whatever the scope or day, so unlike a rollup
                // card's rows (`DashboardReadLedger.failed`) they can never be
                // another view's.
                guard let read = await RenderReadiness.task("pace-chart", priority: .userInitiated, operation: {
                    AccountHeading.all(in: ModelContext(container))
                }).value, reads.land(ticket, sameView: { _, _ in true }) else { return }
                onRead(read)
            }
    }
}
