import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The window: a sidebar with the five tabs, the one that is open, and around it whose numbers
/// these are and how old.
struct ContentView: View {
    enum Destination: String, Identifiable, CaseIterable {
        case dashboard, history, projects, models, settings

        var id: String { rawValue }

        var title: String {
            switch self {
            case .dashboard: "Dashboard"
            case .history: "History"
            case .projects: "Projects"
            case .models: "Models"
            case .settings: "Settings"
            }
        }

        /// Filled when it is the open one, where the symbol has such a form.
        func systemImage(selected: Bool) -> String {
            switch self {
            case .dashboard: "gauge.with.dots.needle.bottom.50percent"
            case .history: "calendar"
            case .projects: selected ? "folder.fill" : "folder"
            case .models: selected ? "cpu.fill" : "cpu"
            case .settings: selected ? "gearshape.fill" : "gearshape"
            }
        }
    }

    /// Kept, as somebody may live in History.
    @SceneStorage("pacer.sidebar.selection") private var open = Destination.dashboard
    /// Ours, so that the README's pictures can have the window without its sidebar.
    @State private var columns = NavigationSplitViewVisibility.all

    var body: some View {
        // The split view has it as a binding only, and that makes no body run (AGENTS.md).
        let _ = columns
        NavigationSplitView(columnVisibility: $columns) {
            DashboardSidebar(selection: $open)
        } detail: {
            // The title and the toolbar hang on this and not on the tab. On the tab they would be
            // made anew with each switch, and stand there empty for a moment.
            VStack(spacing: 0) {
                EngineLine()
                tab.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .navigationTitle(open.title)
            .modifier(LimitsInTitle())
            .modifier(ModelColors())
            .toolbar {
                ToolbarItem(placement: .primaryAction) { AccountScopeControl() }
                // Or the two would share one capsule, and the pill is no control.
                if #available(macOS 26.0, *) { ToolbarSpacer(.fixed, placement: .primaryAction) }
                ToolbarItem(placement: .primaryAction) { ToolbarFreshness() }
            }
        }
        .navigationSplitViewStyle(.balanced)
        // Half of a 13-inch screen.
        .frame(minWidth: 880, minHeight: 620)
        .onChange(of: DashboardWindow.request.tab, initial: true) { _, wanted in
            guard let wanted else { return }
            DashboardWindow.request.tab = nil
            open = wanted
        }
        // `make record SCENARIO=tabs` walks the tabs this way: no input event, and no change of
        // what is in front. Only its object reaches a sandboxed app.
        .onReceive(DistributedNotificationCenter.default().publisher(for: .pacerSelectDestinationExternal)) { note in
            guard let wanted = (note.object as? String).flatMap(Destination.init) else { return }
            Log.write("Navigation", "tab → \(wanted.rawValue) (external request)")
            open = wanted
        }
        .onReceive(NotificationCenter.default.publisher(for: .pacerScreenshotSidebar)) { note in
            columns = (note.object as? Bool) == true ? .detailOnly : .all
        }
        .onChange(of: open) { _, now in
            Log.write("Navigation", "tab → \(now.rawValue)")
            TelemetryCounters.add("ui.tab.\(now.rawValue)")
            AnalyticsUsage.shared.tabShown(now.rawValue)
        }
        .onAppear { AnalyticsUsage.shared.tabShown(open.rawValue) }
    }

    /// Each takes the place of its line as it is built (docs/mac-app-design.md, "The order of work").
    @ViewBuilder
    private var tab: some View {
        switch open {
        case .dashboard: DashboardView()
        case .history: HistoryView()
        case .projects: ProjectsView()
        case .models: ModelsView()
        case .settings:
            Text("\(open.title) is not here yet.").foregroundStyle(.secondary)
        }
    }
}

/// "5h 23% • 7d 41%" under the title, which the Dock and ⌘-Tab show too.
private struct LimitsInTitle: ViewModifier {
    @State private var limits = Answer<ShownLimits>()

    func body(content: Content) -> some View {
        let account = UsageScope.shared.accountId
        let shown = limits.isOfAnother ? nil : limits.value
        content
            .navigationSubtitle(shown?.title(now: PacerViewClock.minute.now) ?? "")
            .reads($limits, on: [.limits, .accounts], for: ShownLimits.Question(account: account, pinned: [])) {
                try await ShownLimits($0, $1)
            }
    }
}

/// A model that this version does not know yet gets a color from where it stands among all that
/// were ever used, so those are asked for, but not often.
private struct ModelColors: ViewModifier {
    @State private var used = Answer<[String]>()

    func body(content: Content) -> some View {
        content.reads($used, on: [.usage], for: UsageQuestion(by: [.model]), atMostEvery: .seconds(600)) {
            let models = try await $0.usage($1).rows.compactMap(\.model)
            pacerRefreshModelPalette(observed: models)
            return models
        }
    }
}

extension Notification.Name {
    /// From a run for the README: hide the sidebar (`true`) or show it.
    static let pacerScreenshotSidebar = Notification.Name("PacerScreenshotSidebar")

    /// From another process, with the name of a tab.
    static let pacerSelectDestinationExternal = Notification.Name("com.ericandrechek.pacer.selectDestination")
}
