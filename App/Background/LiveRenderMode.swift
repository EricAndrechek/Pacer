import AppKit
import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI
import Synchronization

/// `make render-live`: the app's own views with a daemon's real numbers, as pictures.
///
/// A process of the same bundle beside the Pacer that somebody works with. It has no window, can
/// not come to the front and asks only what any view asks, of the daemon at `PACER_SOCKET` or the
/// owner's own. `PACER_RENDER_LIVE` names the accounts (`auto`: all together, then each) and
/// `PACER_RENDER_PAGES` the pages, or all of them. With `PACER_RENDER_HOLD` in seconds nothing is
/// drawn to a file: each page stays mounted that long and the log says what it cost, the app and
/// in questions the daemon. With accounts named then, the pages are held for each in turn.
@MainActor
enum LiveRenderMode {
    /// A page that shows usage is drawn for each account, as `live-<page>-<account>.png`.
    enum Page: String, CaseIterable {
        /// What stands in the menu bar, with the chips that are chosen in Settings.
        case label
        /// What drops down from it.
        case menu
        /// What is around the tabs: whose numbers, how old, and the line for an engine that does
        /// not answer. That one is there when `PACER_SOCKET` is nobody's and the account is `all`.
        case frame
        /// The window's left side, in each state that an update can be in.
        case sidebar
        /// The window to send feedback, in each state.
        case feedback
        /// The first tab, whole.
        case dashboard
        /// The tabs.
        case history, models
        /// The detail of today, and that of the session that cost the most today: all of it, where
        /// the app has as much as fits.
        case day, session
        /// The Projects tab.
        case projects
        /// The detail of the project that cost the most.
        case project
        /// What the forecast chip opens, of the first limit with a forecast: every model beside the
        /// one on the dashboard.
        case compare
        /// The sheets over the Projects tab, to join projects and to make collections.
        case projectSheets
        /// The Settings tab.
        case settings
        /// The window that sets Pacer up and the banner at the top of the dashboard, in each state.
        case setup
        /// Every widget in every size.
        case widgets
        /// The pictures of the pace charts that can be shared.
        case share
        /// The About window, as a build made from source has it.
        case about
        /// All that is there while the window is open on its first tab, as somebody who keeps it
        /// open has it: the menu bar's label, its closed menu, what is around the tabs and the
        /// Dashboard. For `PACER_RENDER_HOLD`, so only when it is named.
        case open
        /// The Dashboard's cards by what they ask together, for `PACER_RENDER_HOLD` to say which
        /// of them costs what: the two tiles at the top, the limits, today, and the days before.
        case strip, pace, today, days

        /// Only when named: they are in `dashboard` already.
        static let onlyHeld: Set<Page> = [.open, .strip, .pace, .today, .days]
        /// The daemon's estimate between two readings, made up: the label, the menu, the pace card's
        /// columns and the widgets, each with one, also before an engine on this Mac gives any.
        case live
    }

    private struct Picture {
        var name: String
        var width: CGFloat
        var scheme = ColorScheme.dark
        /// Of all accounts together, in light colors too.
        var isAlsoLight = false
        var view: AnyView
    }

    static func run() async {
        let environment = ProcessInfo.processInfo.environment
        let named = (environment["PACER_RENDER_PAGES"] ?? "").split(separator: ",")
        let pages = named.isEmpty ? Page.allCases.filter { !Page.onlyHeld.contains($0) } : named.compactMap { Page(rawValue: String($0)) }
        // That none answers is known after a few seconds, and is in the picture then.
        while CoreFeed.shared.engine == .unknown { try? await Task.sleep(for: .milliseconds(50)) }
        if let seconds = environment["PACER_RENDER_HOLD"].flatMap(Double.init) {
            // The scope that is stored, unless some are named: then the pages are held for each in
            // turn, as somebody has them who walks the tabs and switches the account.
            let named = environment["PACER_RENDER_LIVE"] ?? "auto"
            return await measure(pages, seconds, scopes: named == "auto" ? nil : await accounts(named))
        }
        let accounts = await accounts(environment["PACER_RENDER_LIVE"] ?? "")
        log("rendering \(accounts.count) scope(s) → \(ScreenshotMode.outputDirectory.path)")

        for account in accounts {
            UsageScope.shared.selectEphemeral(account)
            // The same end of it in a file's name as in the name that the daemon gives.
            let name = account.map { String($0.suffix(4)) } ?? "all"
            for page in pages {
                guard var picture = await picture(of: page) else { continue }
                await draw(picture, as: "\(page.rawValue)-\(name)")
                guard picture.isAlsoLight, account == nil else { continue }
                picture.scheme = .light
                await draw(picture, as: "\(page.rawValue)-\(name)-light")
            }
        }
        for page in pages {
            for picture in states(of: page) { await draw(picture, as: "\(page.rawValue)-\(picture.name)") }
        }
        log("done")
    }

    /// What a page costs while the daemon has news, beside what the process costs without any.
    private static func measure(_ pages: [Page], _ seconds: Double, scopes: [String?]?) async {
        func report(_ name: String, _ seconds: Double, _ hold: () async -> Void) async {
            await OffscreenRenderer.settle(seconds: 2)
            let before = ProcessUsage.now()
            let askedBefore = PacerClientLoad.ofThisProcess.now
            _ = ReadsDrawn.shared.take()
            let chartsBefore = PaceChartView.bodies.load(ordering: .relaxed)
            let routesBefore = PacerClientLoad.ofThisProcess.byRoute
            await hold()
            let heap = HeapHeld.now()
            let after = ProcessUsage.now()
            let asked = PacerClientLoad.ofThisProcess.now - askedBefore
            let share = (after.processorSeconds - before.processorSeconds) / seconds * 100
            // What the page costs the engine too: each question is work there.
            func aMinute(_ count: Int) -> Double { Double(count) / seconds * 60 }
            log(String(format: "%@: %.2f%% of one core over %.0f s, %.0f MB (peak %.0f MB) · a minute: %.0f changes, "
                           + "%.0f questions, %.0f kB received, %.0f kB decoded",
                       name, share, seconds, Double(after.footprint) / 1_048_576,
                       Double(after.peakFootprint) / 1_048_576, aMinute(asked.changes), aMinute(asked.questions),
                       aMinute(asked.received) / 1024, aMinute(asked.decoded) / 1024))
            // Of which, by what was asked, the largest first.
            let routes = PacerClientLoad.ofThisProcess.byRoute.compactMap { route, now -> (String, Int, Int)? in
                let before = routesBefore[route] ?? .init()
                let questions = now.questions - before.questions
                return questions > 0 ? (route, questions, now.received - before.received) : nil
            }.sorted { ($1.2, $0.0) < ($0.2, $1.0) }
            if !routes.isEmpty {
                log("  asked a minute: " + routes.prefix(24).map {
                    String(format: "%@ %.1f (%.0f kB)", $0.0, aMinute($0.1), aMinute($0.2) / 1024)
                }.joined(separator: ", "))
            }
            // Which answers were others, and so drawn: where the processor time above comes from.
            let drawn = ReadsDrawn.shared.take()
            if !drawn.isEmpty {
                log("  drawn anew a minute: " + drawn.prefix(24).map {
                    String(format: "%@ %.1f", $0.place, aMinute($0.times))
                }.joined(separator: ", "))
            }
            // A footprint counts what was freed and not handed back too (`HeapHeld`).
            log(String(format: "  heap at its end: %.0f MB in use of %.0f MB held",
                       Double(heap.inUse) / 1_048_576, Double(heap.held) / 1_048_576))
            // A card drawn again is to leave its chart alone, unless what the chart draws is other.
            let charts = PaceChartView.bodies.load(ordering: .relaxed) - chartsBefore
            if charts > 0 { log(String(format: "  pace charts laid out a minute: %.1f", aMinute(charts))) }
        }
        // What the process costs without any view is the same each second.
        let idle = min(seconds, 20)
        await report("nothing", idle) { await OffscreenRenderer.settle(seconds: idle) }
        for (number, scope) in (scopes ?? [UsageScope.shared.accountId]).enumerated() {
            if scopes != nil { UsageScope.shared.selectEphemeral(scope) }
            for page in pages {
                guard let picture = await picture(of: page) else { continue }
                // By its place in the list: an account's id is not for a log.
                let name = scopes == nil ? page.rawValue : "\(page.rawValue), scope \(number + 1)"
                await report(name, seconds) {
                    await OffscreenRenderer.hold(picture.view, width: picture.width, for: seconds)
                }
            }
        }
    }

    private static func accounts(_ wanted: String) async -> [String?] {
        guard wanted == "auto" else { return wanted.split(separator: ",").map { $0 == "all" ? nil : String($0) } }
        do {
            return [nil] + (try await ScopeChoice.read(CoreFeed.shared.client)).map(\.id)
        } catch {
            log("✗ no daemon answers at \(CoreFeed.socket): \(error)")
            exit(2)
        }
    }

    private static func picture(of page: Page) async -> Picture? {
        switch page {
        case .label:
            // As high as a menu bar, and at its start.
            Picture(name: "", width: 300, view: AnyView(
                MenuBarLabel()
                    .frame(width: 280, height: 24, alignment: .leading)
                    .background(Color(nsColor: .windowBackgroundColor))))
        case .menu:
            // On a menu's own surface, which is not what cards stand on.
            Picture(name: "", width: MenuDropdown.width, isAlsoLight: true, view: AnyView(
                MenuDropdown()
                    .background(Color(nsColor: .windowBackgroundColor))
                    .clipShape(.rect(cornerRadius: 10, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
                    }))
        case .frame:
            Picture(name: "", width: 560, view: AnyView(
                VStack(spacing: 0) {
                    HStack {
                        Spacer()
                        AccountScopeControl()
                        ToolbarFreshness()
                    }
                    .padding(8)
                    EngineLine()
                }
                .background(Color(nsColor: .windowBackgroundColor))))
        case .dashboard:
            Picture(name: "", width: 1200, isAlsoLight: true, view: AnyView(DashboardView()))
        case .open:
            Picture(name: "", width: 1200, view: AnyView(
                VStack(spacing: 0) {
                    HStack {
                        MenuBarLabel().frame(height: 24)
                        Spacer()
                        AccountScopeControl()
                        ToolbarFreshness()
                    }
                    .padding(8)
                    EngineLine()
                    DashboardView().readsOfTheWindow()
                }
                // There and not drawn, as the menu is while it is closed.
                .background { MenuDropdown(isInMenu: true).hidden() }))
        case .strip:
            Picture(name: "", width: 1200, view: AnyView(
                NowStrip(account: UsageScope.shared.accountId, onToday: {}) { _, _ in }.padding(20)))
        case .pace:
            Picture(name: "", width: 1200, view: AnyView(
                PaceChartCard(scope: UsageScope.shared.accountId) { _ in }.padding(20)))
        case .today:
            Picture(name: "", width: 1200, view: AnyView(
                TodayCards(account: UsageScope.shared.accountId, onToday: {}).padding(20)))
        case .days:
            Picture(name: "", width: 1200, view: AnyView(
                LastDaysCards(account: UsageScope.shared.accountId) { _ in }.padding(20)))
        case .sidebar, .feedback, .projectSheets, .setup, .about, .live:
            nil
        case .history:
            Picture(name: "", width: 1200, isAlsoLight: true, view: AnyView(
                HistoryView().frame(height: 1650)))
        case .models:
            Picture(name: "", width: 1200, isAlsoLight: true, view: AnyView(ModelsView()))
        case .day:
            Picture(name: "", width: 660, isAlsoLight: true, view: AnyView(
                DayDetailView(day: PacerToday.shared.key).frame(height: 1700)))
        case .session:
            Picture(name: "", width: 620, view: AnyView(
                SessionDetailView(id: await dearestSession() ?? "none", project: "its project").frame(height: 760)))
        case .projects:
            Picture(name: "", width: 1200, isAlsoLight: true, view: AnyView(ProjectsView()))
        case .project:
            Picture(name: "", width: 760, isAlsoLight: true, view: AnyView(await dearestProject().frame(height: 2000)))
        case .compare:
            Picture(name: "", width: 660, isAlsoLight: true, view: AnyView(await firstForecast().frame(height: 1000)))
        case .settings:
            // Tall enough for every card down to the last one, which a shorter picture cut off.
            // Tokens made it taller.
            Picture(name: "", width: 900, isAlsoLight: true, view: AnyView(SettingsView().frame(height: 6200)))
        case .widgets:
            Picture(name: "", width: WidgetsRender.width, isAlsoLight: true,
                    view: AnyView(WidgetsRender.sheet(account: UsageScope.shared.accountId)))
        case .share:
            Picture(name: "", width: 700, isAlsoLight: true, view: AnyView(await ShareRender.current()))
        }
    }

    private static func dearestSession() async -> String? {
        let today = DayUsed.Question(account: UsageScope.shared.accountId, day: PacerToday.shared.key)
        return try? await DayUsed(CoreFeed.shared.client, today).sessions.max { $0.cost < $1.cost }?.id
    }

    /// The limit `PACER_RENDER_WINDOW` names (`seven_day`), else the first of the scope that has a
    /// forecast chip to click, else the first that was read, whose sheet then says why there is
    /// nothing to compare.
    private static func firstForecast() async -> ForecastCompareView {
        let now = PacerClock.now
        let card = try? await PaceCard(CoreFeed.shared.client, scope: UsageScope.shared.accountId, now: now)
        let limits = card?.accounts.flatMap(\.limits) ?? []
        let named = ProcessInfo.processInfo.environment["PACER_RENDER_WINDOW"]
        let limit = limits.first { $0.window == named && $0.used != nil }
            ?? limits.first { $0.atReset(at: now) != nil } ?? limits.first { $0.used != nil }
        return ForecastCompareView(account: limit?.account, window: limit?.window ?? "seven_day")
    }

    private static func dearestProject() async -> ProjectDetailView {
        let tab = ProjectsTab.Question(account: UsageScope.shared.accountId, range: .ninetyDays)
        let first = try? await ProjectsTab(CoreFeed.shared.client, tab).rows.first
        return ProjectDetailView(id: first?.id ?? "none", name: first?.label ?? "its project", range: tab.range)
    }

    /// The same for every account.
    private static func states(of page: Page) -> [Picture] {
        switch page {
        case .label, .menu, .models, .day, .session, .project, .compare, .share, .open, .strip, .pace, .today, .days: []
        case .frame: [ColorScheme.dark, .light].map {
            Picture(name: $0 == .light ? "older-light" : "older", width: 900, scheme: $0, view: AnyView(
                EngineLine(older: OlderEngine(
                    .another(path: "/opt/acme/bin/pacer"), answering: .init(version: "1.0.0", build: 1),
                    own: .init(version: "1.0.0", build: 2)))
                    .background(Color(nsColor: .windowBackgroundColor))))
        }
        case .settings: SettingsRender.states.map {
            Picture(name: $0.name, width: $0.width, scheme: $0.scheme, view: AnyView($0.view))
        }
        case .setup: SetupRender.states.map {
            Picture(name: $0.name, width: $0.width, scheme: $0.scheme, view: AnyView($0.view))
        }
        case .dashboard: [Picture(name: "narrow", width: 660, view: AnyView(DashboardView()))]
        case .history: HistoryRender.states.map { Picture(name: $0.name, width: 1200, view: $0.view) }
        case .sidebar: sidebars
        case .about: [ColorScheme.dark, .light].map {
            Picture(name: $0 == .dark ? "dark" : "light", width: 400, scheme: $0,
                    view: AnyView(AboutView(updater: PacerUpdater(signature: { .noTeam }))))
        }
        case .feedback: feedbackWindows
        case .projects: ProjectsRender.states.map {
            Picture(name: $0.name, width: $0.width, scheme: $0.scheme, view: AnyView($0.view))
        }
        case .projectSheets: ProjectsRender.sheets.map {
            Picture(name: $0.name, width: $0.width, scheme: $0.scheme, view: AnyView($0.view))
        }
        case .widgets: WidgetsRender.states.map { Picture(name: $0.name, width: WidgetsRender.width, view: $0.view) }
        case .live: liveEstimates
        }
    }

    /// Of `LiveSamples`: an estimate, one on a whole number, a reading alone, one that started anew
    /// after a reset, one at the limit and one whose hour is over. The hovers are AppKit's and are
    /// in no picture: `LiveReadoutTests` has their words.
    private static var liveEstimates: [Picture] {
        let now = PacerClock.now
        let chips = MenuBarLabelSettings.Values(
            chips: "icon,five_hour_pct,seven_day_pct,scoped_pct:weekly_scoped|Fable|", iconStyle: "gauge_needle",
            iconDriver: MenuBarWindows.defaultDriverKey, ringWindows: MenuBarWindows.defaultRingWindowKeys.joined(separator: ","))
        let menu = [ColorScheme.dark, .light].map { scheme in
            Picture(name: scheme == .light ? "menu-light" : "menu", width: MenuDropdown.width, scheme: scheme, view: AnyView(
                MenuDropdown(sample: LiveSamples.menu(at: now))
                    .background(Color(nsColor: .windowBackgroundColor))))
        }
        return [
            Picture(name: "label", width: 420, view: AnyView(
                MenuBarLabel(sample: LiveSamples.label(at: now), sampleSettings: chips)
                    .frame(width: 400, height: 24, alignment: .leading)
                    .background(Color(nsColor: .windowBackgroundColor)))),
        ] + menu + [
            Picture(name: "pace", width: 1200, view: AnyView(
                PacerCard("Rate-limit pace") {
                    HStack(alignment: .top, spacing: 20) {
                        ForEach(LiveSamples.columns(at: now)) { PaceColumn(limit: $0, owner: nil, past: nil) }
                    }
                }
                .padding(20)
                .background(Color(nsColor: .windowBackgroundColor)))),
            Picture(name: "widgets", width: WidgetsRender.width, view: AnyView(WidgetsRender.estimates)),
        ]
    }

    private static var sidebars: [Picture] {
        let states = updateStates
        func picture(_ state: UpdateState, _ more: String = "", width: CGFloat = 230,
                     scheme: ColorScheme = .dark) -> Picture {
            Picture(name: state.token + more, width: 230, scheme: scheme,
                    view: AnyView(SidebarRender(state: state, width: width)))
        }
        return states.map { picture($0) }
            + [states.first, states.last].compactMap { $0 }.map { picture($0, "-light", scheme: .light) }
            // As narrow as it can be dragged, where the version is shorter.
            + [states.last].compactMap { $0 }.map { picture($0, "-narrow", width: 166) }
    }

    /// From `PACER_RENDER_UPDATE_STATE`, as "ready:0.9.5,failed", or those that look different.
    private static var updateStates: [UpdateState] {
        let named = (ProcessInfo.processInfo.environment["PACER_RENDER_UPDATE_STATE"] ?? "")
            .split(separator: ",").compactMap { UpdateState(override: String($0)) }
        if !named.isEmpty { return named }
        return [.upToDate, .downloading(version: "9.9.9"), .available(version: "9.9.9"), .readyToInstall(version: "9.9.9")]
    }

    private static var feedbackWindows: [Picture] {
        func picture(_ name: String, _ view: FeedbackView, scheme: ColorScheme = .dark) -> Picture {
            // Its title bar is empty and transparent: the same gap.
            Picture(name: name, width: 480, scheme: scheme, view: AnyView(
                view.padding(.top, 28).background(Color(nsColor: .windowBackgroundColor))))
        }
        let failed = FeedbackView.Phase.failed(FeedbackCopy.failure(.failed(status: 502)) ?? "")
        return FeedbackKind.allCases.map { picture($0.rawValue, FeedbackView(kind: $0, onClose: {})) } + [
            picture("failed", FeedbackView(kind: .problem, phase: failed, onClose: {})),
            picture("filled", FeedbackView(kind: .problem, sample: true, onClose: {})),
            picture("restored", FeedbackView(restoredSample: true, onClose: {})),
            picture("sent", FeedbackView(phase: .sent, onClose: {})),
            picture("another", FeedbackView(kind: .problem, anotherSample: true, onClose: {})),
            picture("idea-light", FeedbackView(kind: .idea, onClose: {}), scheme: .light),
            picture("filled-light", FeedbackView(kind: .problem, sample: true, onClose: {}), scheme: .light),
        ]
    }

    private static func draw(_ picture: Picture, as name: String) async {
        await OffscreenRenderer.render(name: "live-\(name)", width: picture.width, scheme: picture.scheme) {
            picture.view
        }
    }

    private static func log(_ message: String) {
        // lint:allow stderr-write diagnostic mode only (never the user's app): its output is the terminal that started the run
        FileHandle.standardError.write(Data("[Pacer live-render] \(message)\n".utf8))
    }
}

/// Without the material behind the window's, which is not drawn off-screen.
private struct SidebarRender: View {
    let state: UpdateState
    let width: CGFloat
    @State private var selection: ContentView.Destination = .dashboard

    var body: some View {
        DashboardSidebar(selection: $selection)
            .frame(width: width, height: 620)
            .background(Color(nsColor: .windowBackgroundColor))
            // As it appears: they are drawn one after another.
            .onAppear { UpdateStatus.shared.forced = state }
    }
}
