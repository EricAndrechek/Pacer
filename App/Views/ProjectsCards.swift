import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The two cards of the Projects tab, and what a row's menu does. The search and the collection
/// have narrowed `rows` already; the donut's shares are of those too.
struct ProjectsCards: View {
    typealias Row = ProjectsTab.Row

    let rows: [Row]
    let page: ProjectsTab
    /// The collection that `rows` are of, and "" for all.
    let collection: String
    let onOpen: (Row) -> Void
    /// Others are to become part of this one.
    let onJoinOthers: (String) -> Void
    let onNewCollection: () -> Void

    @AppStorage(PacerSettings.Key.projectsSort, store: PacerSettings.store)
    private var sortRaw = UsageColumn.cost.rawValue
    @AppStorage("pacer.projects.sortDescending", store: PacerSettings.store)
    private var sortDescending = true
    @AppStorage("pacer.projects.topSort", store: PacerSettings.store)
    private var topSortRaw = UsageColumn.cost.rawValue
    @AppStorage("pacer.projects.topSortDescending", store: PacerSettings.store)
    private var topSortDescending = true

    @State private var joining: ProjectJoins.Pair?
    @State private var trouble: String?

    var body: some View {
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            topCard
            allCard
        }
        .joinsProjects($joining, trouble: $trouble)
    }

    /// The five with the largest share of what the card is sorted by, and the rest as one line.
    private var topCard: some View {
        let top = PacerShareListData(
            rows: rows, sort: PacerUsageSort(column: topSortRaw, descending: topSortDescending), maxSlices: 5)
        return PacerDonutListCard(
            "Top projects", data: top, labelTitle: "Project",
            accessibilityLabel: "Projects by \(top.donut.metric.title.lowercased())",
            onSort: { topSortRaw = $0.column; topSortDescending = $0.descending },
            onOpen: onOpen)
    }

    private var allCard: some View {
        PacerTableCard("All projects", trailing: {
            Text("\(rows.count) project\(rows.count == 1 ? "" : "s")")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }) {
            PacerUsageTable(
                rows: rows, tableId: "projects", labelTitle: "Project",
                sort: PacerUsageSort(column: sortRaw, descending: sortDescending),
                onSort: { sortRaw = $0.column; sortDescending = $0.descending },
                onOpen: onOpen,
                extraColumns: {
                    PacerUsageColumns.extra(ProjectExtra.sessions, title: "Sessions", of: ProjectExtra.self,
                                            minWidth: 28, idealWidth: 58, visibleByDefault: false) { row in
                        Text("\(row.extra.sessions)")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .lineLimit(1)
                    }
                    PacerUsageColumns.extra(ProjectExtra.lastActive, title: "Last active", of: ProjectExtra.self,
                                            minWidth: 36, idealWidth: 70) { row in
                        LastActive(date: row.extra.lastActive)
                    }
                },
                labelAccessory: { row in
                    ProjectStatusBadge(place: row.extra.place)
                    MembershipDots(collections: held(row).filter { $0.id != collection })
                },
                rowMenu: menu)
        }
    }

    /// As they are listed.
    private func held(_ row: Row) -> [ProjectsTab.Collection] {
        guard !row.extra.collections.isEmpty else { return [] }
        return page.collections.filter { row.extra.collections.contains($0.id) }
    }

    // MARK: A row's menu

    @ViewBuilder
    private func menu(_ row: Row) -> some View {
        if row.id != Usage.unknown {
            Button("Open project") { onOpen(row) }
            if let path = row.extra.path {
                Button("Reveal in Finder") {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                }
            }
            Divider()
            if !page.collections.isEmpty { collectionMenu(row) }
            if page.rows.count > 1 { joinMenu(row) }
            Divider()
        }
        if let place = row.subtitle {
            Button("Copy path") { pacerCopyToPasteboard(place) }
        }
        Button("Copy display name") { pacerCopyToPasteboard(row.label) }
    }

    private func collectionMenu(_ row: Row) -> some View {
        Menu("Add to collection") {
            ForEach(page.collections) { collection in
                let isIn = row.extra.collections.contains(collection.id)
                Button {
                    change {
                        if isIn {
                            try await $0.take(row.id, outOfCollection: collection.id)
                        } else {
                            try await $0.add(row.id, toCollection: collection.id)
                        }
                    }
                } label: {
                    if isIn {
                        Label(collection.name, systemImage: "checkmark")
                    } else {
                        Text(collection.name)
                    }
                }
            }
            Divider()
            Button("New collection…", action: onNewCollection)
        }
    }

    @ViewBuilder
    private func joinMenu(_ row: Row) -> some View {
        Menu("Merge into…") {
            ForEach(page.rows) { other in
                if other.id != row.id, other.id != Usage.unknown {
                    Button(other.label) { joining = .init(project: .init(row), other: .init(other)) }
                }
            }
        }
        Button("Merge others into this…") { onJoinOthers(row.id) }
            .help("Open the bulk-merge dialog with this project preselected as the canonical.")
    }

    private func change(_ what: @escaping @Sendable (PacerClient) async throws -> Void) {
        Task { trouble = await CoreFeed.shared.client.trying(what) }
    }
}

private extension ProjectJoins.Side {
    init(_ row: ProjectsTab.Row) { self.init(id: row.id, name: row.label, place: row.subtitle) }
}

/// "3 min ago", which needs the clock, as nothing else redraws it on an idle Mac.
private struct LastActive: View {
    let date: Date?

    var body: some View {
        if let date {
            PacerMinuteTimeline { now in
                Text(pacerRelative(date, now: now))
                    .help(pacerRelativeExact(date))
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
    }
}

/// The collections that a project is in, as dots: names would make the list restless.
private struct MembershipDots: View {
    let collections: [ProjectsTab.Collection]

    var body: some View {
        if !collections.isEmpty {
            HStack(spacing: 3) {
                ForEach(collections.prefix(5)) {
                    Circle().fill($0.color).frame(width: 6, height: 6)
                }
            }
            .help("In \(collections.map(\.name).joined(separator: ", "))")
        }
    }
}
