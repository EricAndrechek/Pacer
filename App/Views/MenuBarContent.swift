import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Builds the ordered menu-bar window set from live samples: the fixed 5-hour
/// and 7-day blocks (present even before the first sample lands; the 5-hour
/// one drops out for an account that has no 5-hour limit) plus
/// every scoped per-model window in the latest poll (a "Fable" weekly cap and
/// the like). Shared by the status-item label (icon-driver resolution), the
/// dropdown (row listing), and Settings' driver picker so all three agree on
/// the exact same dynamic set. Fully dynamic — no window is named or counted
/// here; a scoped window Anthropic adds appears with zero code change and one
/// that vanishes drops out of the next `latestBatch`.
enum MenuBarWindowSource {
    /// `live` is the account's live meter values (`LiveMeterBoard`), read by
    /// the caller in its `body` so a new value redraws it; each window's
    /// number goes through `LiveMeterReadout` with the reading loaded here.
    static func items(
        fiveHour: LimitSamplePoint?,
        sevenDay: LimitSamplePoint?,
        scoped: [ScopedWindowRow],
        live: [String: LiveMeterValue] = [:],
        now: Date = Date()
    ) -> [MenuBarWindowItem] {
        func readout(_ key: String, _ at: Date?, _ pct: Double?, _ resets: Date?) -> LiveMeterReadout? {
            guard let at, let pct else { return nil }
            return LiveMeterReadout(reading: MeterReading(at: at, percent: pct, resetsAt: resets),
                                    live: live[key], now: now)
        }
        var items: [MenuBarWindowItem] = []
        // The 5-hour block is a placeholder until the first poll, but an
        // account whose poll carries a 7-day window and no 5-hour one has no
        // 5-hour limit at all (verified Ultra). Listing it anyway left an
        // empty "5H" row and, being the default icon driver, a grey icon that
        // never fell back to the 7-day window.
        if !LimitSamplePoint.hasNoFiveHourWindow(hasFiveHour: fiveHour != nil, hasSevenDay: sevenDay != nil) {
            items.append(MenuBarWindowItem(
                key: RateLimitWindowName.fiveHour, displayName: "5-hour",
                usedPercentage: fiveHour?.usedPercentage, resetsAt: fiveHour?.resetsAt,
                duration: MenuBarWindows.fiveHourDuration, group: "",
                isScoped: false, isActive: false,
                readout: readout(RateLimitWindowName.fiveHour, fiveHour?.sampledAt,
                                 fiveHour?.usedPercentage, fiveHour?.resetsAt)))
        }
        items.append(contentsOf: [
            MenuBarWindowItem(
                key: RateLimitWindowName.sevenDay, displayName: "7-day",
                usedPercentage: sevenDay?.usedPercentage, resetsAt: sevenDay?.resetsAt,
                duration: MenuBarWindows.sevenDayDuration, group: "",
                isScoped: false, isActive: false,
                readout: readout(RateLimitWindowName.sevenDay, sevenDay?.sampledAt,
                                 sevenDay?.usedPercentage, sevenDay?.resetsAt)),
        ])
        // Latest poll only. Account-wide `session`/`weekly_all` rows are
        // excluded in the fetch (`LimitScope.modelScopedLimits`) rather than
        // here — they duplicate 5h/7d and were two thirds of the rows.
        for row in scoped.latestBatch() {
            items.append(MenuBarWindowItem(
                key: row.identity, displayName: row.label,
                usedPercentage: row.percent, resetsAt: row.resetsAt,
                duration: WindowSpec.scopedDuration(group: row.group), group: row.group,
                isScoped: true, isActive: row.isActive,
                readout: readout(row.identity, row.sampledAt, row.percent, row.resetsAt)))
        }
        return MenuBarWindows.ordered(items)
    }

    /// The menu bar's window inputs, fetched once per change rather than once
    /// per body evaluation, on `context` (`MenuBarWindowReadings.read` says
    /// what is fetched and why it is bounded). Settings reads them on the main
    /// context; the always-mounted label and dropdown read the same fetches
    /// off the main thread (`MenuBarLabelFeed`, PACER-19; `MenuDropdownFeed`,
    /// #408).
    ///
    /// These were `@Query`s. A `@Query` re-executes whenever the model context
    /// changes, and Pacer's context changes every scan cycle — so the menu bar
    /// re-ran two predicated fetches every couple of seconds, on the main
    /// thread, forever. A profile put **91 of the 92 main-thread samples in
    /// `MenuStatusContent.body` inside those two fetches**, and `windows` is
    /// computed more than once per body, so each evaluation paid twice.
    ///
    /// They were cheap before this session because they had no predicate and
    /// CoreData could serve them from its row cache. Adding `accountId == x`
    /// made every one a real fetch. The fix is not to un-scope them — that
    /// would show the wrong account's windows — but to stop re-running them
    /// when nothing has changed, which is the same signal-gated shape
    /// `PaceChartCard` uses and documents.
    @MainActor
    static func load(_ context: ModelContext, account: String?)
        -> (fixed: [LimitSamplePoint], scoped: [ScopedWindowRow]) {
        let read = MenuBarWindowReadings.read(context, account: account)
        return (read.fixed, read.scoped)
    }
}

/// What renders in the menu bar status item. The displayed content is
/// driven by `PacerSettings.menuBarChipItems()` — an ordered list the user
/// configures in Settings → Menu bar. Any combination of:
///
///   - `.icon`         — `MenuBarIconStyle`-driven SF Symbol; color
///                       warms with the 5-hour usage band.
///   - `.fiveHourPct`  — current 5-hour rate-limit utilization.
///   - `.sevenDayPct`  — current 7-day rate-limit utilization.
///   - `.todayCost`    — today's spend in USD.
///   - `.todayTokens`  — today's token total (K / M / B suffixed).
///   - `.activeModel`  — model name of the most recent TokenSample.
///   - a scoped per-model window chip (`scoped_pct:<identity>`) — that
///                       window's live utilization as "<name> <pct>%"
///                       (e.g. "Fable 49%"); dormant (dropped) when the
///                       window isn't in the account's latest poll.
///
/// Empty chip list = host tears the NSStatusItem down (handled in
/// `PacerAppDelegate.rebuildMenuBarForCurrentChips`).
struct MenuBarLabel: View {
    /// What the label draws from the store: today's spend, tokens and newest
    /// model, and the windows. Read off the main thread, and only when one of
    /// the keys below moves (PACER-19).
    ///
    /// These were four `@Query`s plus a main-thread window load. The label is
    /// hosted in the `NSStatusItem` and never unmounts, and a `@Query`
    /// re-fetches on every save of the store on the main thread, so it paid
    /// a fetch for each its chips read on every save, all day. On a Mac under
    /// memory pressure one of them, a one-row indexed fetch of the newest
    /// turn, held the main thread for over two seconds.
    ///
    /// Kept across scope switches and midnight: the label is not rebuilt for
    /// either (nothing in it is captured at `init` any more), so it shows the
    /// last value until the new key's read lands, a few milliseconds later,
    /// rather than an empty "$0.00" or "—" in between.
    @State private var feed = MenuBarLabelFeed()
    private let menuScope: UsageScope

    /// Only its container is used: every read makes its own context off the
    /// main thread.
    @Environment(\.modelContext) private var menuModelContext

    /// What the usage read depends on, nil when no chip shows spend, tokens or
    /// the model (the default chips show none, and read nothing). Each part is
    /// read here, in `body`, so its change re-runs the read:
    ///
    /// - the local day, so midnight moves today's totals on an idle machine;
    /// - the scope, so a switch with Claude Code quiet still follows it. The
    ///   menu bar is ambient, so an argument exists for it always showing
    ///   every account, but two numbers on screen at once disagreeing about
    ///   "today's cost" is worse than either answer, and the scope is a
    ///   deliberate choice the user made;
    /// - `SampleWriteSignal`, which moves on each scan cycle that wrote turns
    ///   and on nothing else. Its gated copy (`UsageKey.current`, #428): held
    ///   while every display sleeps and moved once on wake.
    private var usageKey: MenuBarLabelFeed.UsageKey? {
        let items = chipItems
        let today = items.contains(.fixed(.todayCost)) || items.contains(.fixed(.todayTokens))
        let model = items.contains(.fixed(.activeModel))
        guard today || model else { return nil }
        return MenuBarLabelFeed.UsageKey.current(
            day: PacerToday.shared.key, account: menuScope.accountId, today: today, model: model)
    }

    /// What the windows read depends on: the write signal (its gated copy,
    /// #428), whose limits (through the observable scope, so a scope or login
    /// switch counts; the store's active row is only the cold-start fallback,
    /// resolved in the read), and the accounts chips are pinned to, so a chip
    /// added in Settings shows at once rather than after the next poll.
    ///
    /// **Why gated.** With every display asleep, each label redraw that moved
    /// a drawn number or the label's width made AppKit lay out and rasterize
    /// the status item again for every menu bar (`NSStatusItem
    /// _updateReplicants`): more than half the main thread's time in a time
    /// profile of a sleeping Mac, for a menu bar nobody could see. Held, the
    /// label redraws once on wake, delivered before anything else runs on the
    /// main thread, so it is current the moment a display lights up.
    private var limitsKey: MenuBarLabelFeed.LimitsKey {
        MenuBarLabelFeed.LimitsKey.current(
            scope: menuScope.accountId, active: menuScope.activeAccountId,
            pinned: Set(chipItems.compactMap(\.pinnedAccountId)).sorted())
    }

    /// Called with the tooltip text whenever it changes, and once on appear.
    ///
    /// The status item mirrors this onto `NSStatusItem.button.toolTip`, the
    /// only tooltip the item has: on macOS 26+ a `.help()` inside SwiftUI
    /// content hosted in a menu-bar surface produces no tooltip at all, and
    /// on macOS 15, where it does, it sat over the button's and showed text
    /// frozen at the last redraw. AppKit's `NSView.toolTip` works on every OS
    /// Pacer supports, and this keeps its ages current (#318).
    private let onTooltipChange: ((String) -> Void)?

    /// `scope` defaults to the shared observable, which is what the AppKit-built
    /// status item has: no parent view can pass it down. Its values are read
    /// in `body` (`usageKey`, `limitsKey`), so a scope switch reaches the label
    /// without rebuilding it. Same shape as `MenuStatusContent.init(scope:)`
    /// (#324, #391); a render passes the scope it wants instead of reading the
    /// persisted one.
    init(scope: UsageScope = .shared, onTooltipChange: ((String) -> Void)? = nil) {
        self.onTooltipChange = onTooltipChange
        menuScope = scope
    }

    /// The four settings below, published only when one of them changes
    /// (`MenuBarLabelSettings`). They were `@AppStorage`, which re-ran this
    /// body on every write to the App Group store, whatever the key: the
    /// telemetry send budget's every ten seconds while sending, all night with
    /// the displays asleep, and a pass that found a clock-driven number moved
    /// laid the status item out again for nobody.
    private var settings: MenuBarLabelSettings.Values { MenuBarLabelSettings.shared.values }

    private var chipsRaw: String { settings.chips }

    private var iconRaw: String { settings.iconStyle }

    /// Which window's utilization paints the single-glyph icon (gauge / ring /
    /// dot). Chosen explicitly; default is the 5-hour window's key. A scoped
    /// identity when the user picked a per-model window; falls back to the
    /// 5-hour window if that window vanishes. (A legacy "" still resolves to
    /// 5-hour.) Unused by the `.activityRings` style, which draws `ringWindowKeys`.
    private var iconDriverRaw: String { settings.iconDriver }

    /// Ordered CSV of up to 3 window keys the `.activityRings` icon draws as
    /// concentric rings (outer → inner). Default is the fixed 5h+7d pair.
    private var ringWindowsRaw: String { settings.ringWindows }

    // MARK: - Derived state

    /// The windows of an account a chip names, each through its own live
    /// values. Built in `body`, so a new live value redraws the chip. The
    /// board's gated copy, like the keys (#428).
    private func pinnedWindows(_ id: String) -> [MenuBarWindowItem]? {
        guard let loaded = feed.limits.pinned[id] else { return nil }
        return MenuBarWindowSource.items(
            fiveHour: loaded.fixed.first { $0.window == RateLimitWindowName.fiveHour },
            sevenDay: loaded.fixed.first { $0.window == RateLimitWindowName.sevenDay },
            scoped: loaded.scoped,
            live: LiveMeterBoard.shared.dashboardValues[id] ?? [:])
    }

    private var chipItems: [PacerSettings.MenuBarChipItem] {
        // Re-parse from the settings CSV so SwiftUI body-eval picks
        // up changes immediately (PacerSettings.menuBarChipItems() reads
        // the same store but isn't reactive on its own). Unknown/empty
        // tokens skipped, duplicates collapsed, order preserved.
        PacerSettings.MenuBarChipItem.parseList(chipsRaw)
    }

    private var fiveHour: LimitSamplePoint? {
        feed.limits.windows.fixed.first { $0.window == "five_hour" }
    }

    private var sevenDay: LimitSamplePoint? {
        feed.limits.windows.fixed.first { $0.window == "seven_day" }
    }

    /// `windows` is read several times per body (the icon driver, the chips,
    /// the rings), so fold it once.
    private var windowsCache: [MenuBarWindowItem] { windows }

    private var iconStyle: PacerSettings.MenuBarIconStyle {
        PacerSettings.MenuBarIconStyle(rawValue: iconRaw) ?? .gaugeNeedle
    }

    /// Every rate-limit window currently in play (5h, 7d, each scoped) — the
    /// candidate set the icon driver picks from — each at its live value.
    /// The board is read here, inside `body`'s evaluation, so a new live
    /// value redraws the label; `Render`'s equality keeps that from
    /// re-rasterizing the status item unless a drawn number moved. Its gated
    /// copy (`dashboardValues`, #428), for the reason `limitsKey` gives.
    ///
    /// The live values are those of the account whose readings these are
    /// (`Limits.account`, assigned in the same turn as the readings), or a
    /// scope switch could pair one login's reading with the other's estimate
    /// for the moment before the new read lands.
    private var windows: [MenuBarWindowItem] {
        let limits = feed.limits
        return MenuBarWindowSource.items(
            fiveHour: fiveHour, sevenDay: sevenDay, scoped: limits.windows.scoped,
            live: limits.account.flatMap { LiveMeterBoard.shared.dashboardValues[$0] } ?? [:])
    }

    /// The window whose utilization drives the icon: the user's pick when it's
    /// present, else the 5-hour anchor. `nil` only with no windows at all.
    private var driverWindow: MenuBarWindowItem? {
        MenuBarWindows.resolveDriver(key: iconDriverRaw, windows: windows)
    }

    /// Ordered ring-window keys parsed from the settings CSV (reactive on
    /// body-eval, unlike `PacerSettings.menuBarRingWindowKeys()`). Deduped, cap
    /// at 3; resolution against `windows` (skipping vanished ones) happens in
    /// `MenuBarWindows.resolveRingWindows`.
    private var ringWindowKeys: [String] {
        var seen = Set<String>()
        var out: [String] = []
        for token in ringWindowsRaw.split(separator: ",") {
            let key = token.trimmingCharacters(in: .whitespaces)
            guard !key.isEmpty, seen.insert(key).inserted else { continue }
            out.append(key)
            if out.count == MenuBarWindows.maxRingWindows { break }
        }
        return out
    }

    /// Icon band from the driver window's utilization. Auto (the default)
    /// resolves to the 5-hour window, so the icon looks exactly as it did
    /// before the driver picker existed.
    private var band: UsageBand? {
        driverWindow?.usedPercentage.map { UsageBand(percentage: $0) }
    }

    private var symbolName: String {
        switch iconStyle {
        case .gaugeNeedle:
            switch band {
            case .green:        return "gauge.with.dots.needle.0percent"
            case .yellow:       return "gauge.with.dots.needle.33percent"
            case .orange:       return "gauge.with.dots.needle.67percent"
            case .red:          return "gauge.with.dots.needle.100percent"
            case nil:           return "gauge.with.dots.needle.0percent"
            }
        case .ringFill:
            switch band {
            case .green, nil:   return "circle.dotted"
            case .yellow:       return "circle.lefthalf.filled"
            case .orange:       return "circle.righthalf.filled"
            case .red:          return "circle.fill"
            }
        case .dot:
            return "circle.fill"
        case .activityRings:
            // Unused — `.activityRings` renders an ActivityRings view
            // instead of an SF Symbol. Returning a value keeps the
            // switch exhaustive without forcing a runtime guard
            // around the symbol-name property.
            return "circle.fill"
        }
    }

    // MARK: - Chip data

    private var todayCost: Double { feed.usage.costUSD }

    private var todayTokens: Int64 { feed.usage.tokens }

    private var activeModel: String? {
        feed.usage.latestModel.map(pacerModelDisplayName)
    }

    /// Whether the 5h-percent chip should prefix itself with "5h ". When
    /// it's the only window chip on screen, the prefix is redundant; when
    /// the 7-day chip or any scoped-window chip (each of which carries its
    /// own name, e.g. "Fable 49%") is also visible, the "5h " prefix keeps
    /// the bare percentage unambiguous.
    private var fiveHourNeedsPrefix: Bool {
        chipItems.contains { item in
            switch item {
            case .fixed(.sevenDayPct): return true
            case .scoped:              return true
            case .account:             return true
            default:                   return false
            }
        }
    }

    /// Tooltip shown on hover. Apple's Battery / Wi-Fi / Volume status
    /// items all surface a one-line summary on hover; ours had nothing.
    /// We dump whatever the chips don't already show so the user can
    /// hover for the "everything else."
    ///
    /// Every window's number as the chips write it (an estimate with its
    /// decimal, #318) and the reading under it: "5h: 42.6% (read 42% 3m
    /// ago)". The reading is said every time, not only when the estimate
    /// differs, so the hover always answers "what did Anthropic last say".
    ///
    /// `aged: false` leaves the ages out. That version is what `Render`
    /// carries, so the status item re-rasterizes on a number moving, never
    /// on a minute passing; the aged one goes straight to AppKit
    /// (`onTooltipChange`), on every change and on each instant of
    /// `PacerReadAge.Schedule`, with every other age on screen.
    private func tooltip(aged: Bool, now: Date = PacerClock.now) -> String {
        // Every window's used% (5h / 7d / each scoped), short-labelled. With no
        // scoped windows this reproduces the prior "5h: X% • 7d: Y%" line.
        var parts: [String] = []
        for w in windows {
            guard let pct = w.usedPercentage else { continue }
            let label: String
            switch w.key {
            case RateLimitWindowName.fiveHour: label = "5h"
            case RateLimitWindowName.sevenDay: label = "7d"
            default: label = w.displayName
            }
            var read = ""
            if let readout = w.readout {
                read = " (\(aged ? pacerMeterReadText(readout, now: now) : readout.readText(age: nil)))"
            }
            parts.append("\(label): \(PacerMeterFormat.percent(pct, isEstimate: w.isEstimate))\(read)")
        }
        // Tooltip's reset hint reads from the 5-hour sample. When that
        // sample's cycle has already ended (Pacer hasn't ingested a fresh
        // one — see #3/#4), don't show "resets X ago" — that confuses
        // "ago" as a past event when it's actually "Pacer is behind."
        if let resets = fiveHour?.resetsAt {
            let cycle = DisplayCycle.resolve(resetsAt: resets, duration: 5 * 3600)
            parts.append(cycle.isAwaiting
                ? "5h cycle reset, awaiting fresh sample"
                : (aged ? "resets \(pacerRelative(resets, now: now))" : "resets"))
        }
        if parts.isEmpty {
            return "Pacer — collecting…"
        }
        return parts.joined(separator: " • ")
    }

    /// When each window's reading behind the tooltip was taken.
    private var readingTimes: [Date] { windows.compactMap { $0.readout?.reading.at } }

    // MARK: - Layout

    /// The fully-resolved render payload — exactly what the status item
    /// draws. Recomputed on every body evaluation (cheap: small derivations
    /// over values already read), but the NSStatusItem only re-rasterizes
    /// when this value changes, because the chrome below is wrapped in an
    /// EquatableView. Without this gate the always-visible menu-bar item
    /// re-rendered (and re-rasterized via `cacheDisplayInRect`) whenever a
    /// key or a read moved — a scan cycle that touched no displayed value, a
    /// live value's tenth on a chip that draws whole numbers. Same remedy as
    /// the PR #102 toolbar pill.
    private var rendered: Render {
        // `compactMap`: a scoped chip whose window isn't in the latest poll
        // resolves to nil and is dropped (dormant) — never drawn as a blank
        // or a phantom 0%.
        Render(items: chipItems.compactMap(resolve), tooltip: tooltip(aged: false))
    }

    /// Resolve one chip item to its render payload, or `nil` when it should be
    /// dropped from the label — a scoped-window chip whose window isn't in the
    /// active account's latest poll (dormant). Fixed chips always resolve.
    private func resolve(_ item: PacerSettings.MenuBarChipItem) -> Render.Item? {
        switch item {
        case .fixed(.icon):
            guard iconStyle == .activityRings else {
                return .symbol(name: symbolName, band: band)
            }
            // Resolve the configured ring windows against the live set (vanished
            // windows skipped, capped at 3, 5-hour fallback so it's never empty),
            // then hand the render the ordered utilization for each ring.
            let rings = MenuBarWindows.resolveRingWindows(keys: ringWindowKeys, windows: windows)
            // nil stays nil: a window with no reading draws as an empty grey
            // track, not as a 0% ring in the green band (#241).
            return .rings(rings.map(\.usedPercentage))
        case .fixed(.fiveHourPct):
            let w = windows.first { $0.key == RateLimitWindowName.fiveHour }
            // No 5-hour window on this account (verified Ultra): the default
            // chip would otherwise be a permanent "—". Show the 7-day number
            // in its place, or nothing when a 7-day chip is already there.
            if w == nil, let week = windows.first(where: { $0.key == RateLimitWindowName.sevenDay }) {
                guard !chipItems.contains(.fixed(.sevenDayPct)) else { return nil }
                return .percent(prefix: "7d ", pct: week.usedPercentage, isEstimate: week.isEstimate)
            }
            return .percent(prefix: fiveHourNeedsPrefix ? "5h " : nil,
                            pct: w?.usedPercentage, isEstimate: w?.isEstimate ?? false)
        case .fixed(.sevenDayPct):
            let w = windows.first { $0.key == RateLimitWindowName.sevenDay }
            return .percent(prefix: "7d ", pct: w?.usedPercentage, isEstimate: w?.isEstimate ?? false)
        case .fixed(.todayCost):
            return .text(pacerCost(todayCost))
        case .fixed(.todayTokens):
            return .text(pacerTokens(todayTokens))
        case .fixed(.activeModel):
            return .text(activeModel ?? "—")
        case .account(let accountId, let key):
            // The account's own windows, and its own name in front of the
            // number — a chip that does not say whose percentage it is has no
            // business existing on a surface with several accounts on it.
            guard let window = pinnedWindows(accountId)?.first(where: { $0.key == key }),
                  let pct = window.usedPercentage else { return nil }
            let label = feed.limits.accountLabels[accountId] ?? window.displayName
            return .percent(prefix: "\(label) ", pct: pct, isEstimate: window.isEstimate)
        case .scoped(let identity):
            // Read the scoped window's live % from the same dynamic window set
            // the dropdown / icon-driver use (active account's latest batch).
            // Absent ⇒ dormant: return nil so the chip drops out.
            guard let window = windows.first(where: { $0.key == identity }),
                  let pct = window.usedPercentage else { return nil }
            // Same "<name> <pct>%" shape + band coloring as the fixed % chips,
            // e.g. "Fable 49%".
            return .percent(prefix: "\(window.displayName) ", pct: pct, isEstimate: window.isEstimate)
        }
    }

    /// Everything `body` reads to draw one pass, read once.
    private struct Pass {
        var usageKey: MenuBarLabelFeed.UsageKey?
        var limitsKey: MenuBarLabelFeed.LimitsKey
        var rendered: Render
        var readingTimes: [Date]
    }

    /// The last pass, drawn again unchanged once quit begins (#475).
    @State private var frozen = TerminationFreeze<Pass>()

    var body: some View {
        // Read here, so a change to any part re-runs `body` and restarts the
        // task keyed on it. Captured once, so the read is for exactly the key
        // the task was started with.
        //
        // Once quit begins the last pass is drawn again and nothing else is
        // read (`TerminationFreeze`), so a scan cycle, poll or live-meter
        // publish during the shutdown no longer redraws the label, and the
        // keys stay put, so neither load restarts. Same view, same identity:
        // the status item keeps what it showed until the process ends.
        MainThreadTrail.mark("menu bar label")
        let pass = frozen.resolve(isTerminating: TerminationGate.shared.isTerminating) {
            // `self.`: the locals below share these names, and Swift 6.2 (Xcode 26)
            // resolves them to those locals here, a circular reference.
            Pass(usageKey: self.usageKey, limitsKey: self.limitsKey,
                 rendered: self.rendered, readingTimes: self.readingTimes)
        }
        let usageKey = pass.usageKey
        let limitsKey = pass.limitsKey
        // `.equatable()` gates AppKit's re-rasterization: the outer view
        // re-evaluates when a key or a read value moves (cheap: no fetch is
        // made here), but the hosted status item only redraws when `rendered`
        // actually differs.
        return MenuBarLabelContent(rendered: pass.rendered).equatable()
            // No fetch on the main thread: each load reads on a fresh context
            // in a detached task and assigns its values in one turn.
            .task(id: limitsKey) {
                await feed.loadLimits(limitsKey, from: menuModelContext.container)
            }
            .task(id: usageKey) {
                guard let usageKey else { return }
                await feed.loadUsage(usageKey, from: menuModelContext.container)
            }
            // `initial: true` so the button gets a tooltip on first draw, not
            // only after the first value change.
            .onChange(of: pass.rendered.tooltip, initial: true) { _, _ in
                onTooltipChange?(tooltip(aged: true))
            }
            // A new reading of the same value leaves the ageless text as it
            // was, and its "read … ago" would otherwise wait for the minute
            // push to say "now". Kept out of `Render`, so it re-rasterizes
            // nothing.
            .onChange(of: pass.readingTimes) { _, _ in
                onTooltipChange?(tooltip(aged: true))
            }
            // The tooltip's ages, its "resets in 2 hr" and its
            // awaiting-a-new-cycle line are judged against the clock, and
            // this body re-runs only on data: idle, the hover hint kept the
            // last poll's countdown. Re-pushed on each whole minute, the
            // instants every age label in the app changes on
            // (`PacerReadAge.Schedule`), straight to AppKit, not through
            // SwiftUI state, so a hover hint never re-rasterizes the status
            // item.
            .task {
                while !Task.isCancelled {
                    let next = PacerReadAge.nextChange(after: Date())
                    try? await Task.sleep(for: .seconds(max(0.05, next.timeIntervalSinceNow)))
                    // Nobody can hover a menu bar while every display sleeps:
                    // held, then one push at the real time on wake (#428).
                    await ViewRefreshGate.shared.untilAwake()
                    // Quitting: the label is frozen, and so is its hover hint.
                    if Task.isCancelled || TerminationGate.shared.isTerminating { break }
                    MainThreadTrail.mark("menu bar tooltip")
                    onTooltipChange?(tooltip(aged: true, now: max(next, Date())))
                }
            }
    }

    /// Equatable render payload — captures exactly what the status item
    /// draws (resolved per-chip items + tooltip) so the chrome only
    /// re-renders on a real change.
    struct Render: Equatable {
        enum Item: Equatable {
            /// SF Symbol icon (gauge / ring-fill / dot styles); `band` tints it.
            case symbol(name: String, band: UsageBand?)
            /// Activity-ring icon: 1–3 concentric rings, outer → inner. Each
            /// element is that ring's window utilization (0–100), which drives
            /// both the ring fill and its per-ring band color; nil is a window
            /// with no reading yet.
            case rings([Double?])
            /// Window utilization chip; nil pct renders "—". `prefix` is the
            /// "5h " / "7d " disambiguator. `isEstimate`: the live meter's
            /// estimate, drawn with its decimal (#318).
            case percent(prefix: String?, pct: Double?, isEstimate: Bool)
            /// Plain text chip (cost / tokens / model).
            case text(String)
        }
        var items: [Item]
        var tooltip: String
    }
}

/// The status-item chrome, isolated behind `Equatable` so a no-op redraw of
/// the label is a true no-op down to AppKit's `cacheDisplayInRect`. There
/// is deliberately NO animation — the colored icon and numbers carry the
/// signal; the old one-shot scale pulse was removed as wasted per-frame
/// work in an always-on status item.
private struct MenuBarLabelContent: View, Equatable {
    let rendered: MenuBarLabel.Render

    /// The items only: the tooltip is AppKit's (`onTooltipChange`) and this
    /// view does not draw it, so its text moving (an estimate's tenth, a new
    /// reading) must not re-rasterize the status item.
    nonisolated static func == (lhs: MenuBarLabelContent, rhs: MenuBarLabelContent) -> Bool {
        lhs.rendered.items == rhs.rendered.items
    }

    var body: some View {
        // No outer padding — the NSStatusBarButton already adds the
        // menu-bar's standard side margins. Spacing between chips comes
        // from the HStack's own `spacing:`.
        HStack(spacing: 6) {
            ForEach(Array(rendered.items.enumerated()), id: \.offset) { _, item in
                itemView(item)
            }
        }
    }

    @ViewBuilder
    private func itemView(_ item: MenuBarLabel.Render.Item) -> some View {
        switch item {
        case let .symbol(name, band):
            // `.monochrome` (not `.palette`) so the symbol renders in one
            // solid tint at full strength like Battery / Wi-Fi.
            Image(systemName: name)
                .symbolRenderingMode(.monochrome)
                .foregroundStyle(Self.bandColor(band))
        case let .rings(percents):
            // Apple Watch-style concentric rings (outer → inner), one per
            // configured window. Each ring's fill + color come from its window's
            // utilization band. Three rings get a slightly larger frame so the
            // innermost stays legible; two rings keep the original 14pt so the
            // default icon is pixel-identical to before.
            ActivityRings(rings: percents.map { pct in
                guard let pct else { return ActivityRings.Ring(progress: 0, color: .secondary) }
                return ActivityRings.Ring(progress: pct / 100,
                                          color: UsageBand(percentage: pct).color)
            })
            .frame(width: percents.count >= 3 ? 17 : 14,
                   height: percents.count >= 3 ? 17 : 14)
        case let .percent(prefix, pct, isEstimate):
            // Percent text warms to red only at the red band — yellow /
            // orange stay primary (colored text reads poorly in the menu
            // bar); the icon carries the band coloring. A decimal marks an
            // estimate, "5h 51.3%"; a reading is whole (`PacerMeterValue`).
            // No animation either way.
            if let pct {
                PacerMeterValue(pct, isEstimate: isEstimate,
                                color: UsageBand(percentage: pct).valueTextColor,
                                prefix: prefix ?? "")
            } else {
                Text((prefix ?? "") + "—")
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        case let .text(text):
            Text(text)
                .monospacedDigit()
                .foregroundStyle(.primary)
        }
    }

    /// Icon tint by band. `.primary` at green so Pacer reads as a healthy,
    /// active item next to Battery / Wi-Fi rather than greyed out at the
    /// common low-usage state. nil — no reading for the driving window, as
    /// for a login Pacer has only just seen (#241) — is `.secondary`, the
    /// same grey as the chips' "—", so it never passes for 0%.
    private static func bandColor(_ band: UsageBand?) -> Color {
        switch band {
        case nil:         return .secondary
        case .green:      return .primary
        case .yellow:     return .yellow
        case .orange:     return .orange
        case .red:        return .red
        }
    }
}

/// The "data" portion of the status-bar NSMenu: one block per account, one
/// fuel bar per window, then today's totals. Hosted in a single
/// `NSMenuItem.view` (see `PacerAppDelegate.buildStatusMenu`) so the action
/// items (Open / Settings / Quit) below it can be real `NSMenuItem`s with
/// native chrome, keyboard shortcuts, and macOS's automatic menu-bar handoff
/// behavior.
///
/// **The layout (#318, the owner's "fuel bars").** Each account is its name
/// (a green dot and "signed in" for the login Claude Code is using), a row
/// per window (5H, 7D, each scoped cap) and one muted caption line:
///
///     work • signed in
///     5H    [▓░···|·········]   0.8%
///     7D    [▓▓▓▓▓▓|▓▓▓░····]  54.5%
///     FABLE [····|··········]     0%
///     weekly limit in 28 hr · 5-hour resets in 4 hr
///
/// - The bar (`PacerFuelBar`) is the window's use, in its `UsageBand`
///   colour; an estimate's extra part is a lighter tail; the tick is where
///   even pace would be by now. The value is `PacerMeterFormat`'s: whole
///   for a reading, one decimal for an estimate.
/// - An idle window shows a muted "idle" and an empty bar
///   (`MenuBarWindowItem.fuelRow`).
/// - The caption says only the reset and forecast facts that matter, the
///   most urgent first, two at most (`AccountCaption`), in the forecast
///   chip's words (`ForecastChip`), on the shared minute schedule.
///
/// What the rings, "pace 43%", "read 50%" and the per-row "resets in" /
/// "limit in" captions said, the bar, its tick, its tail and the account's
/// caption now say once. The Tokens row went with them: the approved
/// layout keeps Today and Outlook.
///
/// Why this exists separately from `MenuBarLabel`: the label is what
/// shows in the menu bar all the time (gauge + chips); this is what
/// drops down when the user clicks.
struct MenuStatusContent: View {
    /// What the dropdown draws from the store, read off the main thread when
    /// one of the keys below moves (#408). See `MenuDropdownFeed` for what was
    /// fetched on the main thread before, and why that mattered here.
    ///
    /// The app's feed is made by `PacerAppDelegate`, which reads it when it
    /// builds the menu, and is handed in, so it outlives this view:
    /// `MenuBarKeyedContent` rebuilds the view on a scope switch (not at
    /// midnight, #519: the day is a read key in `body`), and the dropdown
    /// keeps showing the last values until the new key's read lands, a few
    /// milliseconds later, rather than "$0.00" or empty bars in between. A
    /// render makes its own.
    @State private var feed: MenuDropdownFeed
    /// Models with no price yet: a Today total that includes one carries the
    /// mark. Read in `body`, and the dropdown re-runs `body` on every open.
    @State private var pricePending = PricePending.shared

    /// An input, not a read of the stored value: a render walks scopes
    /// ephemerally (`UsageScope.selectEphemeral`), and the live menu follows the
    /// same observable, so both group by the scope they were handed (#324).
    private let menuScope: UsageScope

    /// Only its container is used: every read makes its own context off the
    /// main thread.
    @Environment(\.modelContext) private var menuModelContext

    /// What the Today row's read depends on, each part read here so its change
    /// re-runs the read: the local day, the spend scope,
    /// `SampleWriteSignal`, which moves on each scan cycle that wrote turns
    /// (its gated copy, like every write signal this view keys on, #428: the
    /// dropdown redrew after every scan and poll while closed, and while
    /// every display slept; a wake delivers what was held before anything
    /// else runs), and the opening, so every open re-reads, as the blocks do.
    /// The opening also tells the gate someone is looking
    /// (`menuWillOpen`), which delivers anything still held.
    ///
    /// The scope is the window's. The menu bar is ambient, so an argument
    /// exists for it always showing every account — but two numbers on screen
    /// at once disagreeing about "today's cost" is worse than either answer,
    /// and the scope is a deliberate choice the user made.
    static func todayKey(scope: UsageScope) -> MenuBarLabelFeed.UsageKey {
        MenuBarLabelFeed.UsageKey.current(
            day: PacerToday.shared.key, account: scope.accountId, today: true, model: false,
            opening: StatusMenuOpening.shared.count)
    }

    /// What the blocks' read depends on: the rate-limit write signal (gated,
    /// see `todayKey`); whose limits, through the observable scope so a login
    /// switch under "All accounts" counts (the store's active row is only the
    /// cold-start fallback, resolved in the read); which clients are active,
    /// which moves the grouping (#245); and the opening, so every open
    /// re-reads.
    static func limitsKey(scope: UsageScope) -> MenuDropdownFeed.LimitsKey {
        MenuDropdownFeed.LimitsKey.current(
            scope: scope.accountId, active: scope.activeAccountId,
            clients: AccountClientsMonitor.shared.generation,
            opening: StatusMenuOpening.shared.count)
    }

    /// The active clients the limits read groups by, as of now. Read when a
    /// read starts, never in `body`: the monitor's clock moves on every scan
    /// cycle, and `limitsKey` already carries its generation.
    static func activeClients() -> MenuDropdownFeed.ActiveClients {
        let monitor = AccountClientsMonitor.shared
        return Dictionary(uniqueKeysWithValues: monitor.activeAccountIds.map { id in
            (id, PacerClientChip.others(monitor.active(on: id)).map(\.label))
        })
    }

    /// Read both halves for the current keys: what the delegate runs when it
    /// builds the menu, so the first opening after launch finds them read.
    static func load(_ feed: MenuDropdownFeed, scope: UsageScope, from container: ModelContainer) async {
        await feed.loadToday(todayKey(scope: scope), from: container)
        await feed.loadLimits(limitsKey(scope: scope), clients: activeClients(), from: container)
    }

    // MARK: - Blocks

    /// The block id of the one-account layout, which follows the scope.
    static let scopeBlock = "scope"

    /// One account's block: its name, whether it is the signed-in login, and
    /// its windows at their live values.
    struct Block: Identifiable {
        let id: String
        /// Whose engine answers for its windows; nil follows the scope.
        let account: String?
        /// Nil for a single-account user, who has no question to answer.
        let name: String?
        /// True: a green dot and "signed in". False (the one-account layout
        /// pinned to another login): an orange "not signed in". Nil: neither.
        let signedIn: Bool?
        let clients: [String]
        let windows: [MenuBarWindowItem]
    }

    /// One window's row as drawn at the menu's opening.
    struct Row: Identifiable {
        let window: MenuBarWindowItem
        let fuel: MenuBarFuelRow
        var id: String { window.key }
    }

    /// Every block the dropdown lists: one per active account when they run
    /// concurrently, else the scope's account (`MenuDropdownFeed.readLimits`
    /// decides which, and names them). Built in `body` from the last read,
    /// with no fetch, so a new live value redraws it.
    ///
    /// Before the first read lands, the scope's block with no readings: the
    /// 5-hour and 7-day rows say "—", as they do before a first poll, rather
    /// than 0%.
    private var blocks: [Block] {
        let limits = feed.limits
            ?? MenuDropdownFeed.Limits(grouped: false, blocks: [.init(account: nil)])
        return limits.blocks.map { block in
            Block(id: limits.grouped ? block.account ?? Self.scopeBlock : Self.scopeBlock,
                  account: block.account, name: block.name, signedIn: block.signedIn,
                  clients: block.clients,
                  windows: Self.windows(block.readings, account: block.account))
        }
    }

    /// An account's windows: 5h, 7d, then each scoped per-model window in the
    /// latest poll, in the dashboard's glued-heroes order, each at the live
    /// value of the account whose readings these are, so a scope switch never
    /// pairs one login's reading with the other's estimate. The board's gated
    /// copy, like the keys (`todayKey`).
    private static func windows(_ readings: MenuBarWindowReadings, account: String?) -> [MenuBarWindowItem] {
        MenuBarWindowSource.items(
            fiveHour: readings.fixed.first { $0.window == RateLimitWindowName.fiveHour },
            sevenDay: readings.fixed.first { $0.window == RateLimitWindowName.sevenDay },
            scoped: readings.scoped,
            live: account.flatMap { LiveMeterBoard.shared.dashboardValues[$0] } ?? [:])
    }

    // MARK: - Forecasts

    /// Each block's forecast per window: the engine's outlook and where it
    /// ends at the reset, the two `ForecastChip.make` reads, asked with the
    /// live value the row shows as the card asks them. The caption words
    /// them (`AccountCaption`).
    struct WindowForecast: Sendable {
        let outlook: UsageIntelligenceEngine.BurnOutlook?
        let end: Estimate?
    }

    /// What one block asks the engine: its windows, each with the live value
    /// its row shows.
    struct EnginePlan: Sendable {
        struct Window: Sendable {
            let key: String
            let isScoped: Bool
            let live: LiveMeterValue?
        }
        let block: String
        let account: String?
        let windows: [Window]

        /// Changes with the window set and with each live value's whole
        /// point, the forecast's own resolution, so a re-ask follows the
        /// number rather than every tenth.
        var key: String {
            block + ":" + windows.map { "\($0.key)=\($0.live.map { Int($0.percent) } ?? -1)" }
                .joined(separator: ",")
        }
    }

    @Environment(\.usageEngines) private var engines
    @State private var forecasts: [String: [String: WindowForecast]] = [:]
    @State private var todayEOD: Estimate?
    @State private var pacePercentile: Double?
    /// Bumped by each engine recompute, so the asking task restarts.
    @State private var engineTick = 0
    /// One ask in flight, the latest request queued behind it — the gate
    /// `PaceChartCard.runProjectionRefresh` uses, for the same reason. A
    /// restart does not stop the ask it was waiting on (`askEngine` is
    /// detached), and dropping that answer as cancelled left the dropdown on
    /// "Outlook —" with no forecasts whenever restarts (a burst of recomputes,
    /// a live value crossing a point) came faster than one ask finished.
    @State private var isAskingEngine = false
    @State private var queuedPlans: [EnginePlan]?

    private func refreshEngine(_ plans: [EnginePlan]) async {
        guard !isAskingEngine else {
            queuedPlans = plans
            return
        }
        isAskingEngine = true
        var next: [EnginePlan]? = plans
        while let current = next {
            queuedPlans = nil
            await askEngineOnce(current)
            next = queuedPlans
        }
        isAskingEngine = false
    }

    private func askEngineOnce(_ plans: [EnginePlan]) async {
        // The menu bar follows the window's scope for spend, so its outlook
        // comes from the same scope's engine: otherwise the dropdown would
        // show one account's cost above every account's projection.
        guard let host = engines else { return }
        let engine = host.engine(forAccount: menuScope.accountId)
        // Rate limits are per account: under "all accounts" the one-account
        // block is the active login's, from its own engine, the one the
        // dashboard's column for that account reads (#303). Each concurrent
        // block asks its own account's engine (#163).
        let limitsEngine = menuScope.accountId.map { host.engine(forAccount: $0) }
            ?? host.rateLimitEngine
        let asked = plans.map { plan in
            (plan: plan, engine: plan.block == Self.scopeBlock ? limitsEngine : host.engine(forAccount: plan.account))
        }
        let askedFor = MenuDropdownEngineScope(day: PacerToday.shared.key, scope: menuScope.accountId)
        // Off the main actor — `burnOutlook` runs `DiurnalBurnModel.fit`, and a
        // launch-time profile found it doing exactly that on the main thread
        // from here. See `askEngine`.
        let computed = await askEngine {
            () -> (forecasts: [String: [String: WindowForecast]], eod: Estimate, pace: Estimate, fittedAt: Date?) in
            var out: [String: [String: WindowForecast]] = [:]
            for entry in asked {
                out[entry.plan.block] = await Self.forecasts(from: entry.engine, windows: entry.plan.windows)
            }
            return (out, await engine.ask(.projectedCost(.today)), await engine.ask(.pace),
                    await engine.fittedAt())
        }
        // A scope switch rebuilds this view (`MenuBarKeyedContent`), so an old
        // account's answer lands in state nothing shows. The day does not
        // (#519): an answer asked before midnight is dropped here, and the
        // new day's ask is already queued behind this one.
        guard askedFor.stillWanted(now: MenuDropdownEngineScope(
            day: PacerToday.shared.key, scope: menuScope.accountId)) else { return }
        forecasts = computed.forecasts
        // Today's only from today's fit: until the engine refits after
        // midnight these are yesterday's, under today's weekday name ("—").
        let today = askedFor.todayAnswersFit(fittedAt: computed.fittedAt)
        todayEOD = today ? computed.eod : nil
        pacePercentile = today && !computed.pace.isInsufficient ? computed.pace.value : nil
    }

    private nonisolated static func forecasts(
        from engine: UsageIntelligenceEngine, windows: [EnginePlan.Window]
    ) async -> [String: WindowForecast] {
        var next: [String: WindowForecast] = [:]
        for w in windows {
            if !w.isScoped, let kind = RateLimitWindowKind(rawValue: w.key) {
                next[w.key] = WindowForecast(outlook: await engine.burnOutlook(window: kind, live: w.live),
                                             end: await engine.ask(.rateLimitOutlook(kind), live: w.live))
            } else {
                next[w.key] = WindowForecast(outlook: await engine.burnOutlook(windowKey: w.key, live: w.live),
                                             end: await engine.ask(.scopedOutlook(w.key), live: w.live))
            }
        }
        return next
    }

    /// `scope` defaults to the shared observable, which is what AppKit-built
    /// hosts have: no parent view can pass it down. Its values are read in
    /// `body` (`todayKey`, `limitsKey`), so a scope switch reaches the reads
    /// without anything captured here. `feed` is the app's, which outlives
    /// this view (see `feed`); nil makes one, for a render.
    init(scope: UsageScope = .shared, feed: MenuDropdownFeed? = nil, drawsOnlyWhileOpen: Bool = false) {
        menuScope = scope
        _feed = State(initialValue: feed ?? MenuDropdownFeed())
        self.drawsOnlyWhileOpen = drawsOnlyWhileOpen
    }

    /// The app's menu draws only while it is open (`MenuDropdownDrawing`,
    /// #505); its reads keep following the data either way. A render, which
    /// has no menu to open, draws every pass.
    private let drawsOnlyWhileOpen: Bool

    /// Today's spend for the scope; nil until the first read lands.
    private var todayCost: Double? { feed.today?.costUSD }

    /// The popover's fixed width, the approved mockup's. Named because the
    /// screenshot harness used to carry its own hard-coded copy, close enough
    /// to pass unnoticed and a visible clip once the two drifted.
    ///
    /// The host (`NSMenuItem.view`) does not re-measure when the SwiftUI
    /// body changes size; `menuWillOpen` re-reads `fittingSize` on each
    /// open, so the height follows the blocks, and the width stays this.
    static let popoverWidth: CGFloat = 300

    var body: some View {
        // Every open re-runs this body, so the bars, the idle states and the
        // captions are judged against the clock at the moment the menu
        // drops, not at the last poll or save. The host is kept between
        // opens and nothing else here moves with the clock.
        let opening = StatusMenuOpening.shared.count
        let isOpen = !drawsOnlyWhileOpen || StatusMenuOpening.shared.isOpen
        MainThreadTrail.mark("menu dropdown reads")
        let now = PacerClock.now
        // Read here, so a change to any part re-runs `body` and restarts the
        // read keyed on it (the opening is part of `limitsKey`, so each open
        // re-reads the blocks, off the main thread). Captured once, so each
        // read is for exactly the key its task was started with.
        let todayKey = Self.todayKey(scope: menuScope)
        let limitsKey = Self.limitsKey(scope: menuScope)
        let todayCost = self.todayCost
        let blocks = self.blocks
        let plans = blocks.map { block in
            EnginePlan(block: block.id, account: block.account, windows: block.windows.map {
                EnginePlan.Window(key: $0.key, isScoped: $0.isScoped, live: $0.readout?.live)
            })
        }
        // The day is part of the ask (#519): the Outlook row's estimate and
        // the pace are today's, and the view is not rebuilt at midnight.
        let engineScope = MenuDropdownEngineScope(day: PacerToday.shared.key, scope: menuScope.accountId)
        let engineKey = plans.map(\.key).joined(separator: "|") + "#\(engineTick)@\(engineScope.day)"
        // Everything the drawn part shows is read here, in this body, and
        // handed in as plain values: a read inside its closure would belong
        // to it and redraw it past the `.equatable()` (AGENTS.md, "A read
        // belongs to whichever body executes it").
        let forecasts = self.forecasts
        let todayEOD = self.todayEOD
        let pacePercentile = self.pacePercentile
        let pending = pricePending.pending(in: feed.today?.today.map(\.model) ?? [])
        // Drawn while the menu is open, once as it closes, and while closed
        // only when its size changes (`MenuDropdownDrawing`): the menu is
        // measured as it opens, from whatever was last drawn. The reads below
        // keep running while it is closed.
        let layout = blocks.map { block in
            MenuDropdownDrawing.Block(
                id: block.id, header: block.name != nil, windows: block.windows.map(\.key),
                caption: Self.showsCaption(Self.rows(block, now: now), forecasts[block.id] ?? [:], now: now))
        }
        return DrawnDropdown(drawing: MenuDropdownDrawing(isOpen: isOpen, opening: opening, layout: layout)) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(blocks.enumerated()), id: \.element.id) { index, block in
                    accountBlock(block, forecasts: forecasts[block.id] ?? [:], now: now, live: isOpen)
                        .padding(.top, index == 0 ? 0 : 12)
                }
                // Native NSMenu items don't have inset separators; ours
                // here is a SwiftUI Divider that runs the content width —
                // close enough that the eye doesn't catch it as "off."
                Divider()
                    .padding(.vertical, 8)
                VStack(alignment: .leading, spacing: 4) {
                    // "—" only before the first read lands, which the delegate
                    // starts when it builds the menu: never a "$0.00" that is
                    // really "not read yet".
                    todayValueRow(label: "Today", value: todayCost.map(pacerCost) ?? "—",
                                  tooltip: todayCost.map(pacerCostExact),
                                  pricePending: pending)
                    outlookRow(spendSoFar: todayCost ?? 0, todayEOD: todayEOD, pacePercentile: pacePercentile)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(width: Self.popoverWidth, alignment: .leading)
        }
        .equatable()
        // No fetch on the main thread: each load reads on a fresh context in
        // a detached task and assigns its values in one turn (#408).
        .task(id: todayKey) {
            await feed.loadToday(todayKey, from: menuModelContext.container)
        }
        .task(id: limitsKey) {
            await feed.loadLimits(limitsKey, clients: Self.activeClients(),
                                  from: menuModelContext.container)
        }
        // Re-ask when the window set changes (a scoped window appears), a
        // live value crosses a whole point, or the engine recomputes. The
        // gate's copy of the recompute, so a sleeping Mac does not ask the
        // engine for a closed menu after every refit (#428).
        .task(id: engineKey) { await refreshEngine(plans) }
        // Yesterday's end-of-day estimate and pace are no answer for today:
        // "—" until answers from a fit made today land, at the engine's first
        // refit after midnight (`todayAnswersFit`). The menu is not drawn for
        // it while closed (its size does not change).
        .onChange(of: engineScope.day) { _, _ in
            // `self.`: the body's locals of the same names are plain copies.
            self.todayEOD = nil
            self.pacePercentile = nil
        }
        .onReceive(ViewRefreshGate.shared.engineRecomputes) { _ in
            engineTick &+= 1
        }
    }

    // MARK: - An account's block

    /// `live`: the menu is open, so the caption follows the minute clock.
    /// Closed, it is drawn once at `now` and holds, with no clock to redraw
    /// it.
    @ViewBuilder
    private func accountBlock(_ block: Block, forecasts: [String: WindowForecast],
                              now: Date, live: Bool) -> some View {
        let rows = Self.rows(block, now: now)
        VStack(alignment: .leading, spacing: 5) {
            if let name = block.name {
                header(block, name: name)
            }
            ForEach(rows) { row in
                barRow(row)
            }
            // Whether the line is there is decided at the opening, so the
            // menu's height (measured then) holds while it stays open; what
            // it says follows the shared minute schedule, held while every
            // display sleeps (#428).
            if Self.showsCaption(rows, forecasts, now: now) {
                Group {
                    if live {
                        PacerMinuteTimeline { tick in
                            // The schedule's entry can predate this opening
                            // when the menu was closed between minutes.
                            Self.caption(rows, forecasts, at: max(tick, now))
                        }
                    } else {
                        Self.caption(rows, forecasts, at: now)
                    }
                }
                .padding(.top, 1)
            }
        }
    }

    /// A block's rows as drawn at `now`.
    private static func rows(_ block: Block, now: Date) -> [Row] {
        block.windows.map { Row(window: $0, fuel: $0.fuelRow(now: now)) }
    }

    /// Whether the block has a caption line: one decision for the drawing and
    /// for the layout signature that decides when a closed menu redraws.
    private static func showsCaption(_ rows: [Row], _ forecasts: [String: WindowForecast], now: Date) -> Bool {
        !AccountCaption.facts(captionWindows(rows, forecasts, at: now), now: now).isEmpty
    }

    private static func caption(_ rows: [Row], _ forecasts: [String: WindowForecast], at: Date) -> some View {
        let text = AccountCaption.text(captionWindows(rows, forecasts, at: at), now: at)
        return Text(text.isEmpty ? " " : text)
            .font(.system(size: 10.5))
            .foregroundStyle(.tertiary)
            .lineLimit(1)
            .truncationMode(.tail)
    }

    /// The caption's inputs: each window with a number, its running cycle's
    /// reset, and its forecast chip as the card would draw it at `at`.
    private static func captionWindows(_ rows: [Row], _ forecasts: [String: WindowForecast],
                                       at: Date) -> [AccountCaption.Window] {
        rows.compactMap { row in
            guard case let .percent(shown, _) = row.fuel.value else { return nil }
            let forecast = forecasts[row.window.key]
            let chip = forecast?.outlook.flatMap { outlook in
                ForecastChip.make(outlook: outlook, endEstimate: forecast?.end,
                                  duration: row.window.duration, usedPct: shown, now: at)
            }
            return AccountCaption.Window(name: row.window.captionName, percent: shown,
                                         resetsAt: row.fuel.resetsAt, forecast: chip)
        }
    }

    /// "work • signed in", "work · not signed in", or just the name.
    @ViewBuilder
    private func header(_ block: Block, name: String) -> some View {
        let active = (block.signedIn == true ? ["signed in"] : []) + block.clients
        let help: String? = block.id == Self.scopeBlock
            ? (block.signedIn == false
               ? "Pacer is scoped to this account, but Claude Code is signed "
                 + "into a different one — your next message is billed elsewhere."
               : "These limits belong to the account Claude Code is using.")
            : nil
        HStack(spacing: 5) {
            if !active.isEmpty {
                Circle()
                    .fill(Color.green)
                    .frame(width: 6, height: 6)
            }
            Text(name)
                .font(.system(size: 12, weight: .semibold))
                .lineLimit(1)
            if !active.isEmpty {
                Text(active.joined(separator: " · "))
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            if block.signedIn == false {
                Text("not signed in")
                    .font(.system(size: 12))
                    .foregroundStyle(.orange)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.bottom, 1)
        .modifier(MenuHelp(text: help))
    }

    /// One window: its label, its bar, its number.
    private func barRow(_ row: Row) -> some View {
        HStack(spacing: 8) {
            // A small accent dot marks the scoped window currently *in effect*.
            HStack(spacing: 3) {
                if row.window.isActive {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: 5, height: 5)
                        .pacerToolTip("Currently in effect")
                }
                Text(row.window.barLabel)
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .tracking(0.4)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            .frame(width: 38, alignment: .leading)

            PacerFuelBar(reading: row.fuel.reading, estimate: row.fuel.estimate, pace: row.fuel.pace)

            rowValue(row)
                .frame(minWidth: 44, alignment: .trailing)
        }
    }

    @ViewBuilder
    private func rowValue(_ row: Row) -> some View {
        switch row.fuel.value {
        case .noReading:
            // An account seen before its first poll (#241): no number, not 0%.
            Text("—")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.tertiary)
                .pacerToolTip("No reading yet")
        case .idle:
            Text("idle")
                .font(.system(size: 12))
                .foregroundStyle(.tertiary)
        case let .percent(pct, isEstimate):
            // Plain: the bar beside it carries the colour (one encoding), and
            // a red number next to a yellow bar would be two answers.
            PacerMeterValue(pct, isEstimate: isEstimate, color: .primary)
                .font(.system(size: 12, weight: .semibold).monospacedDigit())
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                // "read 42% 3m ago", and the estimate's number when it is
                // one. The menu re-reads on every open, so the age is as of
                // the open.
                .pacerToolTip(row.window.readout.map { pacerMeterHelp($0) } ?? "")
        }
    }

    // MARK: - Totals

    /// Fixed Outlook row, same language as the dashboard's Today tile:
    /// "≈$650 by tonight" once the range is actionable, the pace phrase
    /// before that, an em dash while warming up (constant row count).
    @ViewBuilder private func outlookRow(spendSoFar: Double, todayEOD: Estimate?,
                                         pacePercentile: Double?) -> some View {
        let value: String = {
            if let e = todayEOD, IntelligenceFormatting.rangeIsActionable(e, spendSoFar: spendSoFar) {
                return "≈\(IntelligenceFormatting.approxCost(e.value)) by tonight"
            }
            if let p = pacePercentile {
                return IntelligenceFormatting.paceLabel(
                    index: IntelligenceFormatting.ladderIndex(p),
                    dayName: Date().formatted(.dateTime.weekday(.wide)))
            }
            return "—"
        }()
        // The likely range behind the point, where there is one. With the
        // Tokens row gone this is the menu's last row, and the tooltip
        // self-test (`MenuBarTooltipSelfTest`) hovers the bottom rows.
        let help: String = {
            if let e = todayEOD, let band = e.interval80,
               IntelligenceFormatting.rangeIsActionable(e, spendSoFar: spendSoFar) {
                return "Likely \(IntelligenceFormatting.approxCost(band.lowerBound))–"
                    + "\(IntelligenceFormatting.approxCost(band.upperBound)) by midnight"
            }
            return value
        }()
        HStack(spacing: 8) {
            Text("Outlook")
                .font(.system(size: 12))
                .foregroundStyle(.primary)
                .frame(width: 48, alignment: .leading)
            Spacer()
            Text(value)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .help(help)
                .pacerToolTip(help)
        }
    }

    @ViewBuilder
    private func todayValueRow(label: String, value: String, tooltip: String? = nil,
                               pricePending: [String] = []) -> some View {
        HStack(spacing: 8) {
            Text(label)
                .font(.system(size: 12))
                .foregroundStyle(.primary)
                .frame(width: 48, alignment: .leading)
            Spacer()
            HStack(spacing: 4) {
                PacerPricePendingMark(models: pricePending, size: 10, menuBar: true)
                Text(value)
                    .font(.system(size: 13, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.primary)
                    .help(tooltip ?? value)
                    .pacerToolTip(tooltip ?? value)
            }
        }
    }
}

/// The dropdown's drawn part behind `MenuDropdownDrawing`'s equality (#505):
/// skipped while the menu is closed. Every value it shows comes in through
/// `content`, built from reads in `MenuStatusContent.body`.
private struct DrawnDropdown<Content: View>: View, Equatable {
    // `nonisolated` so the `==` `EquatableView` calls off the main actor can
    // read it (the `PillBody` pattern); `MenuDropdownDrawing` is `Sendable`.
    nonisolated let drawing: MenuDropdownDrawing
    let content: () -> Content

    init(drawing: MenuDropdownDrawing, @ViewBuilder content: @escaping () -> Content) {
        self.drawing = drawing
        self.content = content
    }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.drawing == rhs.drawing
    }

    var body: some View {
        MainThreadTrail.mark("menu dropdown")
        return content()
    }
}

/// `.help` and the AppKit tooltip together, only when there is something to
/// say: `.help` alone does nothing in a menu-bar surface on macOS 26+.
private struct MenuHelp: ViewModifier {
    let text: String?

    func body(content: Content) -> some View {
        if let text {
            content.help(text).pacerToolTip(text)
        } else {
            content
        }
    }
}
