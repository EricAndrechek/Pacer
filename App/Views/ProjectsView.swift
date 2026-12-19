import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The search and the collection of the Projects tab. Not `@State` of the page, which is made anew
/// at each visit: they stay for as long as the app runs, and a new launch begins without.
@MainActor
@Observable
final class ProjectsPageState {
    static let shared = ProjectsPageState()
    var searchText = ""
    /// The id of a collection, and "" for all projects.
    var collectionFilter = ""
}

/// The Projects tab: what was used in each project in a range of days, with the collections that
/// people sort them into. The range, the search and the collection narrow all of it.
struct ProjectsView: View {
    /// What the sheet of collections opens with. One value, so that the sheet cannot open with
    /// another collection than the one that was clicked (#140).
    private struct CollectionsSheet: Identifiable {
        enum Mode: Equatable { case manage, new, edit(String) }
        let id = UUID()
        let mode: Mode
    }

    @State private var tab = Answer<ProjectsTab>()
    @State private var page = ProjectsPageState.shared
    /// `page.searchText`, once the typing pauses.
    @State private var search = ProjectsPageState.shared.searchText

    // All of these belong to the page and not to a card: what they open covers the page, and
    // inside its scroll view it would scroll along.
    @State private var modalRoot: PacerModalDestination?
    @State private var collectionsSheet: CollectionsSheet?
    @State private var showsJoins = false
    @State private var joining: JoinProjectsRequest?

    @AppStorage("pacer.projects.range", store: PacerSettings.store)
    private var rangeRaw = TimeRange.ninetyDays.rawValue

    private var range: TimeRange { TimeRange(rawValue: rangeRaw) ?? .ninetyDays }

    var body: some View {
        // Read here, as `PageScaffold` runs its content later, in a body of its own, and a change
        // would redraw that one alone (AGENTS.md, "SwiftUI state and data flow").
        let account = UsageScope.shared.accountId
        let range = range
        let collection = page.collectionFilter
        let typed = page.searchText
        let shown = tab.value
        let trouble = tab.trouble
        let isOfAnother = tab.isOfAnother
        let search = search
        let _ = (showsJoins, collectionsSheet?.id, joining?.id)
        PageScaffold(
            "Projects", subtitle: "Per-project rollup of cost and tokens.",
            trailing: { controls(range) }
        ) {
            VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
                collections(shown, selection: collection)
                if let shown {
                    let rows = shown.rows(in: collection, matching: search)
                    if rows.isEmpty {
                        ProjectsEmptyCard(search: typed)
                    } else {
                        ProjectsCards(
                            rows: rows, page: shown, collection: collection,
                            onOpen: { open($0, range) },
                            onJoinOthers: { joining = JoinProjectsRequest(target: $0) },
                            onNewCollection: { collectionsSheet = .init(mode: .new) })
                    }
                } else if trouble == nil {
                    ProgressView().controlSize(.small).frame(maxWidth: .infinity, minHeight: 120)
                }
            }
            .opacity(isOfAnother ? 0.5 : 1)
        }
        .reads($tab, on: [.usage, .projects, .settings],
               for: ProjectsTab.Question(account: account, range: range)) {
            try await ProjectsTab($0, $1)
        }
        // The search field of macOS, in the bar of the window while this tab is open.
        .searchable(text: $page.searchText, placement: .toolbar, prompt: "Filter projects")
        .task(id: typed) {
            guard typed != self.search else { return }
            try? await Task.sleep(for: .milliseconds(200))
            if !Task.isCancelled { self.search = typed }
        }
        .sheet(isPresented: $showsJoins) {
            ProjectAliasManager()
                .onAppear { Analytics.capture(.detailOpened(.aliasManager)) }
        }
        .sheet(item: $joining) { request in
            JoinProjectsSheet(request: request)
                .onAppear { Analytics.capture(.detailOpened(.bulkMerge)) }
        }
        .sheet(item: $collectionsSheet) { sheet in
            Group {
                switch sheet.mode {
                case .manage: CollectionsManager()
                case .new: CollectionsManager(startNew: true)
                case .edit(let id): CollectionsManager(editCollectionID: id)
                }
            }
            .onAppear { Analytics.capture(.detailOpened(.collectionsManager)) }
        }
        .pacerModalNavigation(modalRoot, root: $modalRoot)
    }

    @ViewBuilder
    private func collections(_ shown: ProjectsTab?, selection: String) -> some View {
        PacerCollectionFilterBar(
            chips: (shown?.collectionsByCost ?? []).map {
                .init(id: $0.id, name: $0.name, hue: $0.color, cost: $0.costUSD)
            },
            selection: selection,
            onSelect: { page.collectionFilter = $0 },
            onNew: { collectionsSheet = .init(mode: .new) },
            onManage: { collectionsSheet = .init(mode: .manage) })
        if let collection = shown?[selection] {
            CollectionHeader(
                collection: collection,
                onEdit: { collectionsSheet = .init(mode: .edit(collection.id)) },
                onClear: { page.collectionFilter = "" })
            if !collection.parts.isEmpty { CollectionPartsCard(collection: collection) }
        }
    }

    /// In the header of the page and not of a card, as both are about all of it.
    private func controls(_ range: TimeRange) -> some View {
        HStack(spacing: 10) {
            Button {
                showsJoins = true
            } label: {
                Label("Aliases…", systemImage: "arrow.triangle.merge")
            }
            .pacerDenseControl()
            .help("Manage project aliases — fold renamed folders, sibling worktrees, and cross-machine paths into one project.")
            Picker("Time range", selection: Binding(get: { range }, set: { rangeRaw = $0.rawValue })) {
                ForEach(TimeRange.allCases) { Text($0.shortLabel).tag($0) }
            }
            .pickerStyle(.segmented)
            .pacerDenseControl()
            .labelsHidden()
        }
    }

    private func open(_ row: ProjectsTab.Row, _ range: TimeRange) {
        // Of these nothing more can be asked.
        guard row.id != Usage.unknown else { return }
        // Not of which: the log is sent with feedback.
        Log.write("Navigation", "open project")
        modalRoot = .project(id: row.id, name: row.label, range: range)
    }
}

/// Where no project is left to show.
private struct ProjectsEmptyCard: View {
    let search: String

    var body: some View {
        PacerCard {
            VStack(alignment: .leading, spacing: 6) {
                if search.isEmpty {
                    Text("No project activity in the selected range.")
                        .font(.body)
                        .foregroundStyle(.secondary)
                    Text("Projects show up automatically as soon as an agent works in a directory.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    HStack(spacing: 8) {
                        Image(systemName: "magnifyingglass")
                            .foregroundStyle(.secondary)
                        Text("No projects match \u{201C}\(search)\u{201D}")
                            .font(.body)
                            .foregroundStyle(.secondary)
                    }
                    Text("Try clearing the filter or widening the time range.")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
            }
        }
    }
}
