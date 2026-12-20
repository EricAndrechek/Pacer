import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Which projects are one, over the Projects tab. There is no list of folders with another name
/// each any more: the daemon finds out by itself what is one repository, and what is left for
/// people are pairs, of which they say that they are one or that they stay two. Each of both can be
/// taken back here.
struct ProjectAliasManager: View {
    @State private var joins = Answer<ProjectJoins>()
    @State private var joining: JoinProjectsRequest?
    @State private var showsFound = false
    @State private var showsApart = false
    @State private var trouble: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let _ = joining?.id
        VStack(alignment: .leading, spacing: 0) {
            header
            Divider().opacity(0.4)
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    joinButton
                    if let trouble {
                        Text(trouble).font(.caption).foregroundStyle(.red)
                    }
                    if let joins = joins.value { lists(joins) }
                    Text("A merge changes no data and can be undone at any time. Every page follows at once.")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .padding(.top, 4)
                }
                .padding(20)
            }
        }
        .frame(width: 640, height: 600)
        .reads($joins, on: [.projects, .settings], for: 0) { daemon, _ in try await ProjectJoins(daemon) }
        .sheet(item: $joining) { request in
            JoinProjectsSheet(request: request)
                .onAppear { Analytics.capture(.detailOpened(.bulkMerge)) }
        }
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Project aliases")
                    .font(.title2)
                    .fontWeight(.semibold)
                Text("Fold a renamed folder, sibling worktree, or restored backup into its current project.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Done") { dismiss() }
                .keyboardShortcut(.defaultAction)
        }
        .padding(20)
    }

    private var joinButton: some View {
        HStack(spacing: 8) {
            Spacer()
            Button {
                joining = JoinProjectsRequest(target: nil)
            } label: {
                Label("Merge projects…", systemImage: "arrow.triangle.merge")
                    .labelStyle(.titleAndIcon)
            }
            .pacerDenseControl()
            .help("Pick the project to keep, and check every one that should fold into it.")
        }
    }

    // MARK: Lists

    @ViewBuilder
    private func lists(_ joins: ProjectJoins) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Eyebrow(text: "Manual")
            if joins.joined.isEmpty {
                Text("No merges by hand yet. Merge a renamed or moved project into its current one here, or right-click a project in the table and choose “Merge into…”.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 2)
            }
            ForEach(joins.joined) { pair in
                row(pair, help: "Undo this merge") { try await $0.forget(pair) }
            }
        }
        if !joins.found.isEmpty {
            disclosure("Auto-detected", joins.found, isExpanded: $showsFound,
                       note: "Pacer found these itself: clones and worktrees with the same git remote, and repositories that got another address, count as one project. Remove one to keep it separate.") { pair in
                row(pair, help: "Keep these two separate") { try await $0.keepApart(pair.project.id, pair.other.id) }
            }
        }
        if !joins.apart.isEmpty {
            disclosure("Kept separate", joins.apart, isExpanded: $showsApart,
                       note: "You said that these are two projects. Remove one to let Pacer decide again.") { pair in
                row(pair, sign: "arrow.left.arrow.right", help: "Let Pacer decide again") { try await $0.forget(pair) }
            }
        }
        if !joins.suggestions.isEmpty {
            Divider().opacity(0.4)
            VStack(alignment: .leading, spacing: 6) {
                Eyebrow(text: "Suggested")
                ForEach(joins.suggestions, content: suggestion)
            }
        }
    }

    private func disclosure(
        _ title: String, _ pairs: [ProjectJoins.Pair], isExpanded: Binding<Bool>, note: String,
        @ViewBuilder row: @escaping (ProjectJoins.Pair) -> some View
    ) -> some View {
        DisclosureGroup(isExpanded: isExpanded) {
            // Hundreds, where somebody has worked with worktrees for long.
            LazyVStack(alignment: .leading, spacing: 6) {
                Text(note)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 4)
                ForEach(pairs, content: row)
            }
            .padding(.top, 2)
        } label: {
            HStack(spacing: 6) {
                Text(title)
                    .font(.system(size: 12, weight: .semibold))
                    .tracking(0.6)
                    .foregroundStyle(.secondary)
                Text("\(pairs.count)")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1)
                    .background(Capsule().fill(Color.secondary.opacity(0.15)))
            }
        }
        .padding(.top, 4)
    }

    private func row(
        _ pair: ProjectJoins.Pair, sign: String = "arrow.right", help: String,
        onRemove: @escaping @Sendable (PacerClient) async throws -> Void
    ) -> some View {
        PairRow(pair: pair, sign: sign, detail: "\(pair.project.place) → \(pair.other.place)", isCode: true) {
            Button(role: .destructive) {
                change(onRemove)
            } label: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help(help)
        }
    }

    private func suggestion(_ suggestion: ProjectJoins.Suggestion) -> some View {
        let (project, other) = (suggestion.pair.project.id, suggestion.pair.other.id)
        return PairRow(pair: suggestion.pair, sign: "arrow.right", detail: suggestion.why, isCode: false) {
            Button("Merge") { change { try await $0.join(project, to: other) } }
                .pacerDenseControl()
            Button {
                change { try await $0.keepApart(project, other) }
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.tertiary)
            }
            .buttonStyle(.borderless)
            .help("Keep these two separate")
        }
    }

    private func change(_ what: @escaping @Sendable (PacerClient) async throws -> Void) {
        Task { trouble = await CoreFeed.shared.client.trying(what) }
    }
}

private struct PairRow<Controls: View>: View {
    let pair: ProjectJoins.Pair
    /// An arrow: which one counts for which.
    let sign: String
    let detail: String
    /// Folders and addresses, on one line.
    let isCode: Bool
    @ViewBuilder let controls: () -> Controls
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text(pair.project.name).help(pair.project.place)
                    Image(systemName: sign)
                        .font(.system(size: 10))
                        .foregroundStyle(.tertiary)
                    Text(pair.other.name).help(pair.other.place)
                }
                .font(.callout)
                Text(detail)
                    .font(isCode ? .system(.caption2, design: .monospaced) : .caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(isCode ? 1 : 3)
                    .truncationMode(.middle)
                    .help(detail)
            }
            Spacer()
            controls()
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }
}
