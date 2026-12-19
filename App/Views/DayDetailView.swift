import AppKit
import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The detail of a day, opened by a click on it in the heatmap or in any chart of days: what it
/// cost and in which hours, then by model, by project and by session.
struct DayDetailView: View {
    /// `2026-12-18`.
    let day: String

    @Environment(\.pacerModalPush) private var push
    @State private var used = Answer<DayUsed>()

    @AppStorage("pacer.dayDetail.modelShareSort", store: PacerSettings.store)
    private var shareColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.dayDetail.modelShareSortDescending", store: PacerSettings.store)
    private var shareDescending = true
    @AppStorage("pacer.dayDetail.modelsSort", store: PacerSettings.store)
    private var modelsColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.dayDetail.modelsSortDescending", store: PacerSettings.store)
    private var modelsDescending = true
    @AppStorage("pacer.dayDetail.projectsSort", store: PacerSettings.store)
    private var projectsColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.dayDetail.projectsSortDescending", store: PacerSettings.store)
    private var projectsDescending = true
    @AppStorage("pacer.dayDetail.sessionsSort", store: PacerSettings.store)
    private var sessionsColumn = UsageColumn.cost.rawValue
    @AppStorage("pacer.dayDetail.sessionsSortDescending", store: PacerSettings.store)
    private var sessionsDescending = true

    var body: some View {
        // Read here and captured, not read inside the frame's stored closure (AGENTS.md).
        let used = self.used
        let share = DetailModalCards.sort(stored: shareColumn, descending: shareDescending)
        let models = DetailModalCards.sort(stored: modelsColumn, descending: modelsDescending)
        let projects = DetailModalCards.sort(
            stored: projectsColumn, descending: projectsDescending, own: [PacerPathExtra.sessions])
        let sessions = PacerSessionsTable.sort(stored: sessionsColumn, descending: sessionsDescending)
        let name = DayNames.full(day)
        PacerModalContent(title: name, subtitle: day, minWidth: 580, idealWidth: 660,
                          minHeight: 480, idealHeight: 620) {
            if let shown = used.value {
                Group {
                    PacerSummaryCard(model: shown.summary) {
                        if shown.isEmpty {
                            Text("no data")
                                .font(.system(size: 11))
                                .foregroundStyle(.tertiary)
                        }
                    }
                    if !shown.models.isEmpty {
                        DetailModalCards.modelShareCard(rows: shown.models, sort: share, subject: name) {
                            (shareColumn, shareDescending) = ($0.column, $0.descending)
                        }
                        DetailModalCards.modelsTableCard(
                            rows: shown.models, tableId: "dayDetail.models", sort: models
                        ) { (modelsColumn, modelsDescending) = ($0.column, $0.descending) }
                    }
                    if !shown.projects.isEmpty { projectsCard(shown.projects, projects) }
                    if !shown.sessions.isEmpty {
                        DetailModalCards.sessionsCard(
                            rows: shown.sessions, tableId: "dayDetail.sessions", showProject: true, sort: sessions,
                            onSort: { (sessionsColumn, sessionsDescending) = ($0.column, $0.descending) },
                            onOpen: { push(.session(id: $0.id, project: $0.extra.projectName)) })
                    }
                }
                .opacity(used.isOfAnother ? 0.5 : 1)
            } else {
                FirstAnswer(trouble: used.trouble)
            }
        }
        .reads($used, on: [.usage, .sessions, .accounts, .projects],
               for: DayUsed.Question(account: UsageScope.shared.accountId, day: day)) {
            try await DayUsed($0, $1)
        }
    }

    private func projectsCard(_ rows: [PathUsageRow], _ sort: PacerUsageSort) -> some View {
        DetailModalCards.pathsTableCard(
            "Projects", labelTitle: "Project", rows: rows, tableId: "dayDetail.projects", sort: sort,
            onSort: { (projectsColumn, projectsDescending) = ($0.column, $0.descending) },
            onOpen: open,
            rowMenu: { row in
                if row.id != Usage.unknown { Button("Open project") { open(row) } }
                if let folder = row.extra.folder {
                    Button("Reveal in Finder") {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                    }
                }
                if row.id != Usage.unknown { Divider() }
                if let place = row.subtitle { Button("Copy path") { pacerCopyToPasteboard(place) } }
                // To the cent, where the row says "$10.8k".
                Button("Copy cost") { pacerCopyToPasteboard(pacerCostExact(row.cost)) }
            })
    }

    /// All of it, and not only what was used on this day.
    private func open(_ row: PathUsageRow) {
        guard row.id != Usage.unknown else { return }
        push(.project(id: row.id, name: row.label, range: .all))
    }
}
