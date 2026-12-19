import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What the sheet of collections opens with. One value, so that the sheet cannot open with another
/// collection than the one that was clicked (#140).
struct CollectionsSheet: Identifiable {
    enum Mode { case manage, new, edit(String) }
    let id = UUID()
    let mode: Mode
}

extension View {
    /// For the Projects and the History tab.
    func collectionsSheet(_ sheet: Binding<CollectionsSheet?>) -> some View {
        self.sheet(item: sheet) { sheet in
            Group {
                switch sheet.mode {
                case .manage: CollectionsManager()
                case .new: CollectionsManager(startNew: true)
                case .edit(let id): CollectionsManager(editCollectionID: id)
                }
            }
            .onAppear { Analytics.capture(.detailOpened(.collectionsManager)) }
        }
    }
}

/// The collections, to make, change and delete, over the Projects and the History tab. A collection
/// is a way to look at some projects together: unlike a merge it changes nothing about them, and a
/// project can be in several.
struct CollectionsManager: View {
    /// Opens the editor of a new one, and no list.
    var startNew = false
    /// Opens the editor of this one, and no list.
    var editCollectionID: String?

    @State private var setUp = Answer<CollectionsSetUp>()
    @State private var fresh = CollectionDraft()
    @State private var editing: CollectionDraft?
    @State private var trouble: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let all = setUp.value
        let edited = editCollectionID.flatMap { all?[$0] }
        let _ = editing?.id
        Group {
            if startNew {
                CollectionEditor(draft: fresh, setUp: all)
            } else if let edited {
                CollectionEditor(draft: CollectionDraft(edited), setUp: all)
            } else if editCollectionID != nil, all == nil {
                Color.clear.frame(width: CollectionEditor.size.width, height: CollectionEditor.size.height)
            } else {
                list(all)
            }
        }
        .reads($setUp, on: [.projects, .settings], for: 0) { daemon, _ in try await CollectionsSetUp(daemon) }
    }

    private func list(_ all: CollectionsSetUp?) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Divider().opacity(0.4)
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    HStack {
                        Spacer()
                        Button {
                            editing = CollectionDraft()
                        } label: {
                            Label("New collection", systemImage: "plus.circle.fill")
                                .labelStyle(.titleAndIcon)
                        }
                        .pacerDenseControl()
                    }
                    if let trouble {
                        Text(trouble).font(.caption).foregroundStyle(.red)
                    }
                    if let all {
                        if all.collections.isEmpty {
                            Text("No collections yet. Create one to roll up several projects — for example everything under a work folder, or a hand-picked set of related repos scattered across your machine.")
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                                .padding(.vertical, 4)
                        }
                        ForEach(all.collections) { collection in
                            CollectionRow(
                                collection: collection,
                                onEdit: { editing = CollectionDraft(collection) },
                                onDelete: { delete(collection.id) })
                        }
                    }
                    Text("A project can be in several collections at once. Collections don't change or hide your projects — they're an overlay you can rank and scope into.")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .padding(.top, 4)
                }
                .padding(20)
            }
        }
        .frame(width: 640, height: 600)
        .sheet(item: $editing) { draft in
            CollectionEditor(draft: draft, setUp: all)
                .onAppear { Analytics.capture(.detailOpened(.collectionEditor)) }
        }
    }

    private var header: some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Collections")
                    .font(.title2).fontWeight(.semibold)
                Text("Group related projects — by hand, by folder rule, or by nesting one collection inside another.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Button("Done") { dismiss() }
                .keyboardShortcut(.defaultAction)
        }
        .padding(20)
    }

    private func delete(_ id: String) {
        Task { trouble = await CoreFeed.shared.client.trying { try await $0.removeCollection(id) } }
    }
}

private struct CollectionRow: View {
    let collection: Collections.Collection
    let onEdit: () -> Void
    let onDelete: () -> Void
    @State private var hovering = false

    var body: some View {
        let count = collection.holds.count
        HStack(spacing: 10) {
            Circle()
                .fill(pacerCollectionColor(collection))
                .frame(width: 10, height: 10)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(collection.name).font(.callout).fontWeight(.medium)
                    if !collection.folders.isEmpty {
                        Chip(text: "rule", systemImage: "line.3.horizontal.decrease.circle", tint: .secondary, size: .compact)
                    }
                    if !collection.inside.isEmpty {
                        Chip(text: "\(collection.inside.count) sub", systemImage: "square.stack.3d.up", tint: .secondary, size: .compact)
                    }
                }
                Text(summary)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Text("\(count) project\(count == 1 ? "" : "s")")
                .font(.caption)
                .foregroundStyle(.secondary)
                .monospacedDigit()
            Button("Edit", action: onEdit)
                .pacerDenseControl()
                .opacity(hovering ? 1 : 0)
            Button(role: .destructive, action: onDelete) {
                Image(systemName: "minus.circle.fill").foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Delete collection (your projects and usage are untouched)")
        }
        .padding(.vertical, 5)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }

    private var summary: String {
        let parts = [
            collection.projects.isEmpty ? nil : "\(collection.projects.count) hand-picked",
            collection.folders.first.map { "rule \(pacerShortPath($0))" },
            collection.inside.isEmpty ? nil : "nested",
        ].compactMap { $0 }
        return parts.isEmpty ? "empty" : parts.joined(separator: " · ")
    }
}
