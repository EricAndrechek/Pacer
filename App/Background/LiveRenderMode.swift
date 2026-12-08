import AppKit
import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Renders the real dashboard, against the real store, to PNGs — so a change
/// can be *looked at* without asking the user to look at it.
///
/// `ScreenshotMode` already hosts views off-screen and spins the run loop so
/// `@Query` fetches and `@State` caches populate before the bitmap is taken.
/// The only thing it could not do is show what the user is actually seeing: it
/// seeds synthetic data by design, because its output ships in the README.
///
/// This reuses the same renderer against `PacerStore`'s real container, opened
/// **read-only**, and walks the scopes. It exists because several rounds of
/// "does this look right to you?" could have been one render and a look.
///
/// The live meter is built once from that store before anything is drawn
/// (`LiveMeterBoard.buildOnce`), so every page shows the estimates the app
/// would, not bare readings. The `menu` page is the menu bar's dropdown.
///
/// Three pages do not depend on the scope and are drawn once per run, in each
/// state they have: `skill` (Settings' Claude Code skill card, #132: every
/// state, as `live-skill-<state>.png`), `sidebar` (the window's sidebar, its footer up to date,
/// downloading and ready to install; `PACER_RENDER_UPDATE_STATE`, e.g.
/// `ready:0.9.5` or `downloading:0.9.5,failed`, names the states instead;
/// the first and last also in light, the last also at the sidebar's narrowest)
/// and `feedback` (the Send Feedback window: each kind, a failed send with the
/// GitHub fallback, filled in with attachments, sent, and two in light).
///
/// Limit resets (#594) have three pages. `pace` draws what the app does:
/// each account's status as last stored, and a ring and "limit reset used"
/// wherever the stored readings show one. `paceResets` is the same card with
/// a made-up status on every account, so the header chip can be looked at
/// before the read has ever answered, and under it the text each chip shows
/// on hover (a tooltip cannot be drawn off-screen). `resetMarks` is the
/// chart on made-up readings with a reset used in them: the account's own
/// (ring and chip), Anthropic's reset of everyone (ring only), in light, and
/// in a column too narrow for the time. The header chip needs several
/// accounts on screen, so use `SCOPES=all`.
///
/// Run it alongside the live app:
///
///     PACER_SCREENSHOT_MODE=1 PACER_RENDER_LIVE=auto \
///     PACER_SCREENSHOT_DIR=/tmp/render open -g -a Pacer
///
/// `auto` means all-accounts plus every account. Or name scopes explicitly:
/// `PACER_RENDER_LIVE=all,<accountId>`.
///
/// `PACER_RENDER_UNPRICED=<model>[,<model>…]` (make: `UNPRICED=`) draws those
/// raw model ids as having no price yet, beside the ones the store says have
/// none, so the "price pending" mark can be looked at on real rows: e.g.
/// `make render-live SCOPES=all PAGES=dashboard,models UNPRICED=claude-opus-4-7`.
///
/// Safety, in order of how badly each would go wrong:
///
/// - **Read-only container.** A second process writing the live store while the
///   app is running is not something to find out about later.
/// - **The scope is set ephemerally.** `UsageScope.select` persists to App Group
///   defaults, which the *running* app reads — walking the scopes with it would
///   leave the user's dashboard wherever this render happened to stop.
/// - **Off-screen and never activated**, inheriting `ScreenshotMode`'s window
///   suppression, because this runs beside an app the user is looking at.
@MainActor
enum LiveRenderMode {

    static var isActive: Bool {
        LaunchMode.isActive(.liveRender)
    }

    /// What to render. Whole tabs by default; `PACER_RENDER_PAGES` takes a
    /// comma-separated subset when iterating on one of them.
    enum Page: String, CaseIterable {
        case dashboard, history, projects, models, now, pace, badges, settings
        /// The compare-models sheet for the scope's 5-hour and 7-day windows.
        case projection, projectionWeekly
        /// The 7-day sheet with the grader line and Speed up control a
        /// catch-up shows (`ProjectionCompareModal.catchUpPreview`): a render
        /// has no arena runtime, so it never has a catch-up of its own. The
        /// weekly window because every plan has one; an Ultra account has no
        /// 5-hour window, so a 5-hour sheet renders empty there.
        case projectionCatchUp
        /// The same sheet sped up on several cores, slowed by memory pressure,
        /// and paused by critical pressure: what only a click on a real
        /// catch-up or real pressure shows otherwise.
        case projectionSpedUp, projectionSlowed, projectionPaused
        /// Every model's info popover, for both windows.
        case modelInfo
        /// The menu bar's dropdown: the SwiftUI content of the status menu
        /// (`MenuStatusContent`), without the native items below it.
        case menu
        /// The window's sidebar with its footer, once per update state
        /// (`variants`).
        case sidebar
        /// The Send Feedback window, once per kind and once after a failed
        /// send (`variants`).
        case feedback
        /// Settings' Claude Code skill card (#132) in every state it has
        /// (`variants`): plugin or copy, both, an install running or failed,
        /// the removal offered or blocked. The `settings` page draws only the
        /// state this Mac is in.
        case skill
        /// History caught mid-switch to each collection (`COLLECTION=`):
        /// opened on All, and on the previous collection when there is one,
        /// then switched with the new read held, so the image is what the page
        /// draws while a collection's read is in flight: the cards it already
        /// had, under the new chip. Each one logs a verdict. Drawn only with
        /// collections to switch to.
        case historySwitch
        /// The pace card with a made-up limit-resets status on every account
        /// (#594), and the text of each header chip's hover under it.
        case paceResets
        /// The pace chart on made-up readings in which a limit reset was
        /// used (`variants`): the detection, the ring and the chip, whatever
        /// this Mac's store holds.
        case resetMarks

        /// Wide enough that the balanced grids take their many-column layout —
        /// a narrow render exercises a fallback the user is not looking at.
        var width: CGFloat {
            switch self {
            case .dashboard, .history, .projects, .models, .historySwitch: return 1200
            // Settings is a single column of cards; wider only stretches them.
            case .settings: return 820
            case .pace, .paceResets: return 1100
            case .resetMarks: return 480
            case .now, .badges: return 900
            case .projection, .projectionWeekly, .projectionCatchUp, .projectionSpedUp, .projectionSlowed,
                 .projectionPaused:
                return 760
            case .modelInfo: return 1040
            case .menu: return MenuStatusContent.popoverWidth
            // The sidebar's ideal width (`DashboardSidebar`).
            case .sidebar: return 230
            case .feedback: return 480
            // The card at the width the Settings column gives it.
            case .skill: return 760
            }
        }

        /// The states a scope-independent page is drawn in, each as its own
        /// PNG (`live-<page>-<suffix>.png`); nil for every other page, which
        /// is drawn once per scope.
        @MainActor var variants: [(suffix: String, scheme: ColorScheme, view: AnyView)]? {
            switch self {
            case .sidebar:
                let states = LiveRenderMode.updateStates
                // Every state in dark, then the two ends of the footer in
                // light, and the ready state at the narrowest the sidebar
                // drags to, where the version takes a shorter form.
                return states.map { state in
                    (state.token, .dark, AnyView(SidebarRender(state: state)))
                } + [states.first, states.last].compactMap { $0 }.map { state in
                    ("\(state.token)-light", .light, AnyView(SidebarRender(state: state)))
                } + [states.last].compactMap { $0 }.map { state in
                    ("\(state.token)-narrow", .dark, AnyView(SidebarRender(state: state, width: 166)))
                }
            case .feedback:
                func window(_ view: FeedbackView) -> AnyView {
                    // Its title bar is empty and transparent: the same gap.
                    AnyView(view.padding(.top, 28).background(Color(nsColor: .windowBackgroundColor)))
                }
                let failed = FeedbackView.Phase.failed(FeedbackCopy.failure(.failed(status: 502)) ?? "")
                var all: [(String, ColorScheme, AnyView)] = FeedbackKind.allCases.map { kind in
                    (kind.rawValue, .dark, window(FeedbackView(kind: kind, onClose: {})))
                }
                all.append(("failed", .dark, window(FeedbackView(kind: .problem, phase: failed, onClose: {}))))
                all.append(("filled", .dark, window(FeedbackView(kind: .problem, sample: true, onClose: {}))))
                all.append(("restored", .dark, window(FeedbackView(restoredSample: true, onClose: {}))))
                all.append(("sent", .dark, window(FeedbackView(phase: .sent, onClose: {}))))
                all.append(("idea-light", .light, window(FeedbackView(kind: .idea, onClose: {}))))
                all.append(("filled-light", .light, window(FeedbackView(kind: .problem, sample: true, onClose: {}))))
                return all
            case .skill:
                func card(_ state: (name: String, snapshot: ClaudeSkillCard.Snapshot,
                                    phase: ClaudeSkillCard.InstallPhase)) -> AnyView {
                    AnyView(ClaudeSkillCard(fixed: state.snapshot, phase: state.phase)
                        .padding(24)
                        .background(Color(nsColor: .windowBackgroundColor)))
                }
                let states = ClaudeSkillCard.renderStates
                return states.map { ($0.name, .dark, card($0)) }
                    + states.filter { $0.name == "none" || $0.name == "both" }
                        .map { ("\($0.name)-light", .light, card($0)) }
            case .resetMarks:
                return [
                    ("used", .dark, AnyView(ResetMarkRender(shared: false))),
                    ("shared", .dark, AnyView(ResetMarkRender(shared: true))),
                    ("used-light", .light, AnyView(ResetMarkRender(shared: false))),
                    ("used-narrow", .dark, AnyView(ResetMarkRender(shared: false, width: 350))),
                ]
            default:
                return nil
            }
        }

        @MainActor @ViewBuilder var view: some View {
            switch self {
            case .dashboard: DashboardView()
            case .history:   HistoryView()
            case .projects:  ProjectsView()
            case .models:    ModelsView()
            case .now:       NowStrip()
            case .pace:      PaceChartCard(limitAccountId: UsageScope.shared.limitAccountId)
            case .badges:    AdvisorBadges(scopeAccountId: UsageScope.shared.accountId)
            // Read-only like every other page here — the cards bind to
            // SwiftData, and this process opens the store read-only, so a
            // stray click is not possible and a write would fail loudly.
            case .settings:  SettingsView()
            case .projection:
                ProjectionCompareModal(windowKey: RateLimitWindowName.fiveHour,
                                       limitAccountId: UsageScope.shared.limitAccountId)
            case .projectionWeekly:
                ProjectionCompareModal(windowKey: RateLimitWindowName.sevenDay,
                                       limitAccountId: UsageScope.shared.limitAccountId)
            case .projectionCatchUp:
                ProjectionCompareModal(windowKey: RateLimitWindowName.sevenDay,
                                       limitAccountId: UsageScope.shared.limitAccountId,
                                       catchUpPreview: ArenaPace(mode: .share(.inUse)))
            case .projectionSpedUp:
                ProjectionCompareModal(windowKey: RateLimitWindowName.sevenDay,
                                       limitAccountId: UsageScope.shared.limitAccountId,
                                       catchUpPreview: ArenaPace(mode: .cores(ArenaWorkerPolicy.forThisMac),
                                                                 speedUpUntil: .distantFuture))
            case .projectionSlowed:
                ProjectionCompareModal(windowKey: RateLimitWindowName.sevenDay,
                                       limitAccountId: UsageScope.shared.limitAccountId,
                                       catchUpPreview: ArenaPace(mode: .share(.lowMemory)))
            case .projectionPaused:
                ProjectionCompareModal(windowKey: RateLimitWindowName.sevenDay,
                                       limitAccountId: UsageScope.shared.limitAccountId,
                                       catchUpPreview: ArenaPace(mode: .paused))
            case .menu:
                // On a menu's own surface, as it drops: the page canvas
                // behind every other render is not what a menu sits on.
                MenuStatusContent()
                    .background(Color(nsColor: .windowBackgroundColor))
                    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
                    )
            case .paceResets:
                VStack(alignment: .leading, spacing: 12) {
                    PaceChartCard(limitAccountId: UsageScope.shared.limitAccountId)
                    ResetHoverText(accounts: LiveRenderMode.sampleResetHovers)
                }
            case .sidebar, .feedback, .skill, .resetMarks:
                // Drawn through `variants`, never here.
                EmptyView()
            case .historySwitch:
                // Drawn once per collection (`renderHistorySwitch`), never here.
                EmptyView()
            case .modelInfo:
                VStack(alignment: .leading, spacing: 0) {
                    Text("5-hour").font(.headline).padding(.horizontal, 16).padding(.top, 16)
                    ModelInfoGallery(windowKey: RateLimitWindowName.fiveHour, duration: 5 * 3600,
                                     limitAccountId: UsageScope.shared.limitAccountId)
                    Text("7-day").font(.headline).padding(.horizontal, 16)
                    ModelInfoGallery(windowKey: RateLimitWindowName.sevenDay, duration: 7 * 86400,
                                     limitAccountId: UsageScope.shared.limitAccountId)
                }
            }
        }
    }

    /// The update states the `sidebar` page is drawn in: up to date,
    /// downloading, available (#470) and ready by default (checking and a
    /// failed check look like up to date there), or what
    /// `PACER_RENDER_UPDATE_STATE` names.
    static var updateStates: [UpdateState] {
        let raw = ProcessInfo.processInfo.environment["PACER_RENDER_UPDATE_STATE"] ?? ""
        let named = raw.split(separator: ",").compactMap { UpdateState(override: String($0)) }
        if !named.isEmpty { return named }
        let next = sampleNextVersion(after: UpdateStatus.currentVersion)
        return [.upToDate, .downloading(version: next), .available(version: next), .readyToInstall(version: next)]
    }

    /// A version for the default renders to offer: the next patch of this
    /// build's, or of the last release when this is a dev build.
    private static func sampleNextVersion(after label: AppVersionLabel) -> String {
        guard case .release(let version) = label.kind else { return "0.9.5" }
        var parts = version.split(separator: ".").compactMap { Int($0) }
        guard parts.count >= 2 else { return "0.9.5" }
        if parts.count == 2 { parts.append(0) }
        parts[parts.count - 1] += 1
        return parts.map(String.init).joined(separator: ".")
    }

    static var pages: [Page] {
        let raw = ProcessInfo.processInfo.environment["PACER_RENDER_PAGES"] ?? ""
        guard !raw.isEmpty else { return Page.allCases }
        return raw.split(separator: ",").compactMap { Page(rawValue: String($0)) }
    }

    /// The scopes to render, from `PACER_RENDER_LIVE`.
    static func scopes(in context: ModelContext) -> [(label: String, accountId: String?)] {
        let raw = ProcessInfo.processInfo.environment["PACER_RENDER_LIVE"] ?? ""
        let accounts = (try? context.fetch(FetchDescriptor<Account>())) ?? []
        if raw == "auto" {
            return [("all", nil)] + accounts.map { (String($0.id.suffix(4)), $0.id) }
        }
        return raw.split(separator: ",").map(String.init).map { token in
            token == "all" ? ("all", nil) : (String(token.suffix(4)), token)
        }
    }

    /// The collections to scope History and Projects to, from
    /// `PACER_RENDER_COLLECTION` (make: `COLLECTION=`): `auto` for every
    /// collection, or a comma-separated list of ids or names. Each is drawn in
    /// addition to the unscoped pages, as `live-<page>-<scope>-<collection>`.
    /// Process-local: `ProjectsPageState` is memory, so the running app's
    /// selection is never touched.
    static func collectionTargets(in context: ModelContext) -> [(label: String, id: String)] {
        let raw = ProcessInfo.processInfo.environment["PACER_RENDER_COLLECTION"] ?? ""
        guard !raw.isEmpty else { return [] }
        let all = (try? context.fetch(FetchDescriptor<ProjectCollection>())) ?? []
        let wanted = raw == "auto" ? all : raw.split(separator: ",").compactMap { token -> ProjectCollection? in
            let t = token.trimmingCharacters(in: .whitespaces)
            return all.first { $0.id == t || $0.name.caseInsensitiveCompare(t) == .orderedSame }
        }
        return wanted.map { c in
            (String(c.name.lowercased().filter { $0.isLetter || $0.isNumber }), c.id)
        }
    }

    /// A read-only handle on the real store.
    static func container() throws -> ModelContainer {
        try ModelContainer(
            for: Schema(PacerStore.allModelTypes),
            configurations: ModelConfiguration(url: try PacerStore.storeURL(), allowsSave: false))
    }

    /// Models to draw as unpriced on top of the store's, from
    /// `PACER_RENDER_UNPRICED`.
    static var forcedUnpriced: Set<String> {
        let raw = ProcessInfo.processInfo.environment["PACER_RENDER_UNPRICED"] ?? ""
        return Set(raw.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty })
    }

    static func run(container: ModelContainer) async {
        let context = ModelContext(container)
        let host = EngineHost(container: container)
        let targets = scopes(in: context)
        let collectionTargets = collectionTargets(in: context)
        log("rendering \(targets.count) scope(s) → \(ScreenshotMode.outputDirectory.path)")

        // No scan runs here to publish the unpriced set, so take the one the
        // app's last reconcile stored, plus any forced for a look at the mark.
        let unpriced = UnpricedModels.stored(in: context).union(forcedUnpriced)
        PricePending.shared.update(unpriced)
        if !unpriced.isEmpty { log("price pending: \(unpriced.sorted().joined(separator: ", "))") }

        // Warm every engine the store has, not just the requested scopes. In
        // parallel mode the pace card asks *each account's* engine even when
        // the scope is "all accounts", and a cold engine answers
        // `.insufficient` — which draws a chart with no forecast and reads as
        // a bug that is really an empty cache. Rendering `SCOPES=all` alone
        // produced exactly that.
        let allAccounts = (try? context.fetch(FetchDescriptor<Account>()))?.map(\.id) ?? []
        for accountId in [nil] + allAccounts.map(Optional.init) {
            let engine = host.engine(forAccount: accountId)
            await Task.detached(priority: .userInitiated) { await engine.recompute() }.value
        }
        log("warmed \(allAccounts.count + 1) engine(s)")

        // The live meter, built once from this read-only store: without it
        // every surface draws Anthropic's last readings, where the app draws
        // its estimates. Nothing rebuilds it after this, and nothing is
        // written.
        await LiveMeterBoard.shared.buildOnce(container: container)
        let live = LiveMeterBoard.shared.values
        log("live meter: \(live.values.reduce(0) { $0 + $1.values.filter(\.isEstimate).count }) estimate(s) "
            + "across \(live.count) account(s)")

        // Each account's limit resets as the app last stored them (#594):
        // nothing unless the read has been switched on and answered. No
        // poller runs here to publish them.
        let storedResets = LimitResetStatusStore.load()
        LimitResetStatusBoard.shared.replace(with: storedResets)
        log("limit resets: a stored status for \(storedResets.count) account(s)")
        // The made-up ones `paceResets` draws instead, in the card's order.
        let listed = (AccountHeading.all(in: context) ?? []).sorted(by: Account.listOrder)
        let sampleResets = sampleResetStatuses(accounts: listed.map(\.id), now: Date())
        sampleResetHovers = listed.compactMap { account in
            sampleResets[account.id].map { status in
                (label: account.shortLabel,
                 chip: PacerLimitResets.countText(status.heldCount(at: Date())),
                 lines: PacerLimitResets.helpLines(status, now: Date()))
            }
        }

        for (index, target) in targets.enumerated() {
            UsageScope.shared.selectEphemeral(target.accountId)
            // Warm this scope's engine before drawing, or every engine-powered
            // caption renders its "warming up" state and the render says
            // nothing about the thing being diagnosed.


            // Whole tabs, not individual cards: a sweep wants everything the
            // user can see, including the parts nobody has thought to suspect.
            // `PACER_RENDER_PAGES` narrows it when iterating on one.
            for page in pages {
                if page == .historySwitch { continue }
                if let variants = page.variants {
                    // The same in every scope: drawn with the first only.
                    guard index == 0 else { continue }
                    for variant in variants {
                        await OffscreenRenderer.render(
                            name: "live-\(page.rawValue)-\(variant.suffix)",
                            width: page.width, scheme: variant.scheme,
                            container: container, engines: host
                        ) { variant.view }
                    }
                    continue
                }
                if page == .paceResets { LimitResetStatusBoard.shared.replace(with: sampleResets) }
                await OffscreenRenderer.render(
                    name: "live-\(page.rawValue)-\(target.label)",
                    width: page.width, scheme: .dark,
                    container: container, engines: host
                ) { page.view }
                if page == .paceResets { LimitResetStatusBoard.shared.replace(with: storedResets) }
            }

            // The pages a collection scopes, once per collection (#200): History
            // and Projects share the selection, so one assignment drives both.
            var previous: (label: String, id: String)?
            for collection in collectionTargets {
                ProjectsPageState.shared.collectionFilter = collection.id
                for page in pages where page == .history || page == .projects {
                    await OffscreenRenderer.render(
                        name: "live-\(page.rawValue)-\(target.label)-\(collection.label)",
                        width: page.width, scheme: .dark,
                        container: container, engines: host
                    ) { page.view }
                }
                ProjectsPageState.shared.collectionFilter = ""
                if pages.contains(.historySwitch) {
                    await renderHistorySwitch(to: collection, from: nil, scope: target.label,
                                              container: container, engines: host)
                    if let previous {
                        await renderHistorySwitch(to: collection, from: previous, scope: target.label,
                                                  container: container, engines: host)
                    }
                }
                previous = collection
            }
        }
        UsageScope.shared.selectEphemeral(UsageScope.storedAccountId)
        ProjectsPageState.shared.collectionFilter = ""
        UpdateStatus.shared.forced = nil
        log("done")
    }

    /// History opened on `from` (All when nil), switched to `to` with the new
    /// read held (`CollectionHistoryReadHold`), drawn, and judged: the page
    /// must still draw `from`'s cards, not the placeholder and not nothing.
    private static func renderHistorySwitch(
        to: (label: String, id: String), from: (label: String, id: String)?,
        scope: String, container: ModelContainer, engines: EngineHost
    ) async {
        let name = "live-historySwitch-\(scope)-\(from?.label ?? "all")-to-\(to.label)"
        ProjectsPageState.shared.collectionFilter = from?.id ?? ""
        CollectionHistoryReadHold.drawnWhileHeld = nil
        await OffscreenRenderer.render(
            name: name, width: Page.historySwitch.width, scheme: .dark,
            container: container, engines: engines
        ) { HistoryMidSwitch(collectionId: to.id) }
        let drawn = CollectionHistoryReadHold.drawnWhileHeld
        CollectionHistoryReadHold.isHeld = false
        CollectionHistoryReadHold.drawnWhileHeld = nil
        ProjectsPageState.shared.collectionFilter = ""

        func describe(_ drawn: CollectionHistoryShown.Drawn?) -> String {
            switch drawn {
            case nil: return "nothing (the switch never happened)"
            case .placeholder?: return "the placeholder"
            case .all?: return "All's cards"
            case .collection(let data)?:
                let id = data.key.collectionId
                if let from, from.id == id { return "\(from.label)'s cards" }
                return "\(id == to.id ? to.label : id)'s cards"
            }
        }
        let kept: Bool
        switch drawn {
        case .all?: kept = from == nil
        case .collection(let data)?: kept = data.key.collectionId == from?.id
        case .placeholder?, nil: kept = false
        }
        let expected = from.map { "\($0.label)'s cards" } ?? "All's cards"
        log("\(kept ? "✓" : "✗") \(name): while \(to.label)'s read was in flight, History drew "
            + "\(describe(drawn))\(kept ? "" : " (expected \(expected))")")
    }

    /// What `paceResets` writes under the card: each account's chip and the
    /// lines of its hover.
    static var sampleResetHovers: [(label: String, chip: String, lines: [String])] = []

    /// A made-up status per account for `paceResets`, different for each so
    /// one render shows the singular, the plural and every kind. Counts and
    /// dates are invented; nothing here was read from Anthropic.
    static func sampleResetStatuses(accounts: [String], now: Date) -> [String: LimitResetStatus] {
        func grant(_ kind: LimitResetStatus.Kind, _ left: Int, days: Double?) -> LimitResetStatus.Grant {
            LimitResetStatus.Grant(kind: kind, left: left, total: left,
                                   endsAt: days.map { now.addingTimeInterval($0 * 86400) },
                                   usableNow: false, paused: false)
        }
        let samples: [[LimitResetStatus.Grant]] = [
            [grant(.weekly, 1, days: 2.2)],
            [grant(.weekly, 1, days: 2.2), grant(.fable, 1, days: 90)],
            [grant(.session, 2, days: 5), grant(.weekly, 1, days: 40)],
            [grant(.full, 1, days: nil)],
        ]
        var out: [String: LimitResetStatus] = [:]
        for (index, account) in accounts.enumerated() {
            out[account] = LimitResetStatus(
                grants: samples[index % samples.count], cooldownUntil: nil, eligible: true,
                ineligibleReason: nil, readAt: now)
        }
        return out
    }

    private static func log(_ message: String) {
        // lint:allow stderr-write diagnostic mode only (never the user's app): its output is the terminal that started the run
        FileHandle.standardError.write(Data("[Pacer live-render] \(message)\n".utf8))
    }
}

/// History opened where `ProjectsPageState` stands, then switched to
/// `collectionId` once the page has drawn, with that switch's read held: the
/// page caught between picking a collection and its read landing.
private struct HistoryMidSwitch: View {
    let collectionId: String

    var body: some View {
        HistoryView()
            .task {
                // A load the renderer waits for, so it captures after the switch.
                let token = RenderReadiness.shared.begin("history.switch")
                defer { RenderReadiness.shared.end(token) }
                // Let the page draw where it opened: its rollup queries, and the
                // read of the collection it opened on, if any, applied a turn
                // after it lands.
                try? await Task.sleep(for: .milliseconds(500))
                while !Task.isCancelled, RenderReadiness.shared.pendingLabels.contains("history.collection") {
                    try? await Task.sleep(for: .milliseconds(100))
                }
                try? await Task.sleep(for: .milliseconds(300))
                guard !Task.isCancelled else { return }
                CollectionHistoryReadHold.isHeld = true
                ProjectsPageState.shared.collectionFilter = collectionId
            }
    }
}

/// The sidebar as the window draws it, with its footer forced into one update
/// state. At the window's minimum height, on the window background: the split
/// view's sidebar material is not drawn off-screen.
private struct SidebarRender: View {
    let state: UpdateState
    /// Narrower than the page, to draw the sidebar dragged in.
    var width: CGFloat?
    @State private var selection: ContentView.Destination = .dashboard

    var body: some View {
        DashboardSidebar(selection: $selection)
            .frame(width: width, height: 620)
            .background(Color(nsColor: .windowBackgroundColor))
            // Set as the view appears, so each variant draws its own state
            // (the renderer draws them one after another).
            .onAppear { UpdateStatus.shared.forced = state }
    }
}

/// The text of each account's limit-resets hover (#594), written out under
/// the card: a tooltip cannot be drawn off-screen.
private struct ResetHoverText: View {
    let accounts: [(label: String, chip: String, lines: [String])]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Made-up statuses. On hover, each account's chip shows:")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(.secondary)
            ForEach(Array(accounts.enumerated()), id: \.offset) { _, account in
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(account.label) · \(account.chip)")
                        .font(.system(size: 11, weight: .medium))
                    ForEach(account.lines, id: \.self) { line in
                        Text(line).font(.system(size: 11)).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .padding(.horizontal, 20)
        .padding(.bottom, 16)
    }
}

/// One window's chart and chip row on made-up readings in which a limit
/// reset was used (#594): the readings go through `PaceSeriesPrep`, so the
/// ring and the chip are what the detection made of them, not drawn by
/// hand. `shared` adds another account's fall inside the hour: Anthropic's
/// reset of everyone, which keeps the ring and drops the chip.
private struct ResetMarkRender: View {
    let shared: Bool
    var width: CGFloat = 420

    /// A 7-day window a day and a half in: up to the limit, held there,
    /// reset, and climbing again.
    private static func readings(now: Date) -> (points: [LimitSamplePoint], fellAt: Date) {
        let start = now.addingTimeInterval(-1.45 * 86400)
        let resets = start.addingTimeInterval(7 * 86400)
        let fellAt = start.addingTimeInterval(1.3 * 86400)
        var points: [LimitSamplePoint] = []
        var at = start
        while at <= now {
            let days = at.timeIntervalSince(start) / 86400
            let level: Double
            if at >= fellAt {
                level = (days - 1.3) / 0.15 * 36
            } else {
                level = min(100, days / 0.9 * 100)
            }
            points.append(LimitSamplePoint(sampledAt: at, window: RateLimitWindowName.sevenDay,
                                           usedPercentage: level, resetsAt: resets))
            at = at.addingTimeInterval(300)
        }
        return (points.reversed(), fellAt)
    }

    var body: some View {
        let now = Date()
        let made = Self.readings(now: now)
        let alone = PaceSeriesPrep.prepare(fixed: made.points, scoped: [], windows: [], now: now)
        let prep = shared
            ? alone.resolvingResetUses(sharedWith: [made.fellAt.addingTimeInterval(600)])
            : alone
        let window = prep.sevenDay
        VStack(alignment: .leading, spacing: 8) {
            Eyebrow(text: shared ? "7-day · every account fell within the hour" : "7-day · a limit reset used")
            HStack(spacing: 6) {
                Chip(text: "+10%/hr", systemImage: "arrow.up.right", tint: .secondary, size: .compact)
                    .fixedSize()
                Chip(text: "may hit limit in 6 hr", tint: .orange, size: .compact)
                    .fixedSize()
                if let usedAt = window.resetUsedAt {
                    PacerLimitResetUsedChip(at: usedAt)
                }
            }
            if let chart = window.baseChart {
                PaceChartView(data: chart.withResetUses(window.resetUses), style: .detailed)
                    .frame(height: 96)
            }
        }
        .padding(16)
        .frame(width: width, alignment: .leading)
        .background(PacerDesign.cardBackground)
        .padding(20)
        .background(Color(nsColor: .windowBackgroundColor))
    }
}
