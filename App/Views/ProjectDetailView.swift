import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// One project, over the page it was opened from: what the page's range cost, its days, its models,
/// its parts, its sessions, and last what it may cost. The cards are in the order of a day's detail,
/// which shares them (`DetailModalCards`).
struct ProjectDetailView: View {
    let id: String
    /// As the page it was opened from calls it, until the daemon has answered.
    let name: String
    let range: TimeRange

    @State private var numbers = Answer<ProjectNumbers>()
    @State private var choices = Answer<ProjectChoices>()
    @State private var joining: ProjectJoins.Pair?
    @State private var trouble: String?
    @State private var joiningOthers: JoinProjectsRequest?
    @Environment(\.pacerModalPush) private var push

    @AppStorage("pacer.projectDetail.modelShareSort", store: PacerSettings.store)
    private var modelShareSortRaw = UsageColumn.cost.rawValue
    @AppStorage("pacer.projectDetail.modelShareSortDescending", store: PacerSettings.store)
    private var modelShareSortDescending = true
    @AppStorage("pacer.projectDetail.modelsSort", store: PacerSettings.store)
    private var modelsSortRaw = UsageColumn.cost.rawValue
    @AppStorage("pacer.projectDetail.modelsSortDescending", store: PacerSettings.store)
    private var modelsSortDescending = true
    @AppStorage("pacer.projectDetail.subprojectsSort", store: PacerSettings.store)
    private var foldersSortRaw = UsageColumn.cost.rawValue
    @AppStorage("pacer.projectDetail.subprojectsSortDescending", store: PacerSettings.store)
    private var foldersSortDescending = true
    @AppStorage("pacer.projectDetail.sessionsSortField", store: PacerSettings.store)
    private var sessionsSortRaw = PacerSessionExtra.lastSeen
    @AppStorage("pacer.projectDetail.sessionsSortDescending", store: PacerSettings.store)
    private var sessionsSortDescending = true

    var body: some View {
        // All that the cards show is read here: `PacerModalContent` runs its content later, in a
        // body of its own (AGENTS.md, "SwiftUI state and data flow").
        let shown = numbers.value
        let unanswered = numbers.trouble
        let name = shown?.project?.name ?? name
        let id = shown?.project?.id ?? id
        let others = (choices.value?.all ?? []).filter { $0.id != id }
        let shareSort = DetailModalCards.sort(stored: modelShareSortRaw, descending: modelShareSortDescending)
        let modelsSort = DetailModalCards.sort(stored: modelsSortRaw, descending: modelsSortDescending)
        let foldersSort = DetailModalCards.sort(stored: foldersSortRaw, descending: foldersSortDescending,
                                                own: [PacerPathExtra.sessions])
        let sessionsSort = PacerSessionsTable.sort(stored: sessionsSortRaw, descending: sessionsSortDescending)
        let _ = joiningOthers?.id
        PacerModalContent(
            title: name, subtitle: shown?.project?.path ?? shown?.project?.repository,
            minWidth: 640, idealWidth: 760, minHeight: 540, idealHeight: 720,
            trailing: { controls(id, name, shown?.project, others) }
        ) {
            if let shown {
                PacerSummaryCard(model: shown.summary) { ProjectStatusBadge(place: shown.project?.place) }
                if !shown.days.isEmpty { daysCard(shown.days, of: name) }
                if !shown.models.isEmpty {
                    DetailModalCards.modelShareCard(
                        rows: shown.models, sort: shareSort, subject: name,
                        onSort: { modelShareSortRaw = $0.column; modelShareSortDescending = $0.descending })
                    DetailModalCards.modelsTableCard(
                        rows: shown.models, tableId: "projectDetail.models", sort: modelsSort,
                        onSort: { modelsSortRaw = $0.column; modelsSortDescending = $0.descending })
                }
                // One alone says what the first card says.
                if shown.folders.count > 1 { foldersCard(shown.folders, sort: foldersSort) }
                if !shown.sessions.isEmpty {
                    DetailModalCards.sessionsCard(
                        rows: shown.sessions, tableId: "projectDetail.sessions", showProject: false,
                        sort: sessionsSort,
                        onSort: { sessionsSortRaw = $0.column; sessionsSortDescending = $0.descending },
                        onOpen: { push(.session(id: $0.id, project: name)) })
                }
                if let project = shown.project { ProjectBudgetCard(project: project) }
            } else {
                FirstAnswer(trouble: unanswered)
            }
        }
        .reads($numbers, on: [.usage, .projects, .sessions, .settings],
               for: ProjectNumbers.Question(id: self.id, account: UsageScope.shared.accountId, range: range)) {
            try await ProjectNumbers($0, $1)
        }
        // Of when each was used last, which need not follow every second of an agent at work.
        .reads($choices, on: [.usage, .projects, .settings], for: 0, atMostEvery: .seconds(60)) { daemon, _ in
            try await ProjectChoices(daemon)
        }
        .sheet(item: $joiningOthers) { request in
            JoinProjectsSheet(request: request)
                .onAppear { Analytics.capture(.detailOpened(.bulkMerge)) }
        }
        .joinsProjects($joining, trouble: $trouble)
    }

    // MARK: In the bar

    @ViewBuilder
    private func controls(
        _ id: String, _ name: String, _ project: Projects.Project?, _ others: [ProjectChoices.Choice]
    ) -> some View {
        if let project {
            Menu {
                if !others.isEmpty {
                    Menu("Merge this project into…") {
                        ForEach(others) { other in
                            Button(other.name) {
                                joining = .init(
                                    project: .init(id: id, name: name, place: project.path ?? project.repository),
                                    other: .init(id: other.id, name: other.name, place: other.detail))
                            }
                        }
                    }
                }
                Button("Merge other projects into this…") { joiningOthers = JoinProjectsRequest(target: id) }
                    .disabled(others.isEmpty)
            } label: {
                Image(systemName: "arrow.triangle.merge")
                    .font(.system(size: 12, weight: .semibold))
                    .frame(width: 22, height: 22)
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .frame(width: 22, height: 22)
            .help("Merge this project with another, or fold others into this one.")
            .accessibilityLabel("Merge")
        }
        if let path = project?.path {
            PacerModalIconButton(
                systemName: "folder", help: "Reveal in Finder", accessibilityLabel: "Reveal in Finder"
            ) {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
            }
        }
    }

    // MARK: Cards

    private func daysCard(_ days: [PacerChartBucket], of name: String) -> some View {
        PacerCard("Daily activity") {
            PacerStackedPartChart(days, kind: .day, onTap: { push(.day($0)) })
                .accessibilityLabel("Daily cost for \(name)")
                .accessibilityHint("Click a bar to drill into that day")
        }
    }

    /// Where in the project the cost went, each folder once for all worktrees.
    private func foldersCard(_ rows: [PathUsageRow], sort: PacerUsageSort) -> some View {
        DetailModalCards.pathsTableCard(
            "Subprojects", labelTitle: "Subpath", rows: rows, tableId: "projectDetail.subprojects", sort: sort,
            onSort: { foldersSortRaw = $0.column; foldersSortDescending = $0.descending },
            rowMenu: { row in
                if let path = row.extra.path {
                    Button("Reveal in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                    }
                    Divider()
                    Button("Copy path") { pacerCopyToPasteboard(path) }
                }
                Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
            })
    }
}
