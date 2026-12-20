import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI
import UniformTypeIdentifiers

/// One collection: its name and colour, the folders and patterns that put projects into it, the
/// projects picked by hand, and the collections inside it. Nothing is saved before Done.
struct CollectionEditor: View {
    static let size = CGSize(width: 620, height: 680)

    /// Nil until the daemon has answered: then the lists to pick from are there.
    private let setUp: CollectionsSetUp?
    @State private var draft: CollectionDraft
    /// The folders of `draft`, each with an identity while it is typed.
    @State private var rules: [Rule]
    @State private var search = ""
    @State private var choosesFolder = false
    @State private var choosingFor: Rule.ID?
    @State private var isSaving = false
    @State private var trouble: String?
    @Environment(\.dismiss) private var dismiss

    struct Rule: Identifiable, Equatable {
        let id = UUID()
        let isPattern: Bool
        var folder: String
    }

    init(draft: CollectionDraft, setUp: CollectionsSetUp?) {
        self.setUp = setUp
        _draft = State(initialValue: draft)
        _rules = State(initialValue: draft.folders.map {
            Rule(isPattern: $0.contains("*") || $0.contains("?"), folder: $0)
        })
    }

    private var isNamed: Bool { !draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        // The form builds its rows late and in their own bodies, so what they show is read here.
        let _ = (draft, rules, search)
        VStack(spacing: 0) {
            header
            Divider().opacity(0.4)
            Form {
                identity
                folders
                projects
                let others = (setUp?.collections ?? []).filter { $0.id != draft.id }
                if !others.isEmpty { nested(others) }
            }
            .formStyle(.grouped)
            Divider().opacity(0.4)
            footer
        }
        .frame(width: Self.size.width, height: Self.size.height)
        .fileImporter(isPresented: $choosesFolder, allowedContentTypes: [.folder]) { result in
            guard let url = try? result.get(), let rule = rules.firstIndex(where: { $0.id == choosingFor })
            else { return }
            rules[rule].folder = url.path
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Circle()
                .fill(pacerCollectionColor(seed: draft.name, hex: draft.hex))
                .frame(width: 14, height: 14)
            Text(draft.isNew ? "New collection" : "Edit collection")
                .font(.title3).fontWeight(.semibold)
            Spacer()
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    private var footer: some View {
        HStack {
            if let trouble {
                Text(trouble).font(.caption).foregroundStyle(.red).lineLimit(2).help(trouble)
            }
            Spacer()
            Button("Cancel", role: .cancel) { dismiss() }
            Button("Done", action: save)
                .keyboardShortcut(.defaultAction)
                .disabled(!isNamed || isSaving)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
    }

    private func chooseFolder(for rule: Rule.ID) {
        choosingFor = rule
        choosesFolder = true
    }

    private func save() {
        var whole = draft
        whole.folders = rules.map(\.folder)
        isSaving = true
        Task { [whole] in
            trouble = await CoreFeed.shared.client.trying { try await $0.save(whole) }
            isSaving = false
            if trouble == nil { dismiss() }
        }
    }

    // MARK: Sections

    private var identity: some View {
        Section {
            TextField("Name", text: $draft.name, prompt: Text("e.g. Frontend, Client work"))
            CollectionColorField(name: draft.name, hex: $draft.hex)
        } header: {
            Text("Identity")
        }
    }

    private var folders: some View {
        Section {
            if rules.isEmpty {
                Text("No rules. Add a folder to auto-include every project under it (now and in future), or a glob pattern for finer matches. A collection works fine with no rules — just hand-pick projects below.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            ForEach($rules) { $rule in
                RuleRow(rule: $rule, onChoose: { chooseFolder(for: rule.id) },
                        onRemove: { rules.removeAll { $0.id == rule.id } })
            }
            HStack {
                Button {
                    let rule = Rule(isPattern: false, folder: "")
                    rules.append(rule)
                    chooseFolder(for: rule.id)
                } label: { Label("Add folder", systemImage: "folder.badge.plus") }
                Button {
                    rules.append(Rule(isPattern: true, folder: ""))
                } label: { Label("Add pattern", systemImage: "asterisk") }
                    .help("Glob pattern, e.g. ~/Code/**/web-* . Use * within a folder and ** across folders.")
                Spacer()
            }
            .pacerDenseControl()
        } header: {
            Text("Rules — auto-include matching projects")
        }
    }

    private var projects: some View {
        let all = setUp?.projects ?? []
        let wanted = search.trimmingCharacters(in: .whitespaces)
        let shown = wanted.isEmpty ? all : all.filter {
            $0.name.localizedCaseInsensitiveContains(wanted) || $0.detail.localizedCaseInsensitiveContains(wanted)
        }
        return Section {
            TextField("Filter projects", text: $search)
                .textFieldStyle(.roundedBorder)
                .pacerDenseControl()
            if shown.isEmpty, setUp != nil {
                Text(wanted.isEmpty ? "No projects seen yet." : "No projects match.")
                    .font(.caption).foregroundStyle(.tertiary)
            }
            ForEach(shown) { project in
                CheckRow(isOn: draft.has(project), onToggle: { draft.toggle(project) }) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(project.name).font(.callout).lineLimit(1).truncationMode(.middle)
                        Text(project.detail)
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.tertiary)
                            .lineLimit(1).truncationMode(.middle)
                    }
                }
            }
        } header: {
            HStack {
                Text("Projects — hand-picked")
                Spacer()
                Text("\(all.count(where: draft.has)) selected").font(.caption2).foregroundStyle(.tertiary)
            }
        }
    }

    private func nested(_ others: [Collections.Collection]) -> some View {
        Section {
            ForEach(others) { other in
                CheckRow(isOn: draft.inside.contains(other.id), onToggle: {
                    if draft.inside.contains(other.id) {
                        draft.inside.removeAll { $0 == other.id }
                    } else {
                        draft.inside.append(other.id)
                    }
                }) {
                    Text(other.name)
                }
            }
        } header: {
            Text("Nest collections")
        } footer: {
            Text("A nested collection's projects roll up into this one too.")
        }
    }
}

private struct CheckRow<Label: View>: View {
    let isOn: Bool
    let onToggle: () -> Void
    @ViewBuilder let label: () -> Label

    var body: some View {
        Button(action: onToggle) {
            HStack(spacing: 8) {
                Image(systemName: isOn ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(isOn ? Color.accentColor : Color.secondary)
                label()
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isOn ? .isSelected : [])
    }
}

/// A folder or a pattern, and the projects that it stands for, as the daemon finds them.
private struct RuleRow: View {
    @Binding var rule: CollectionEditor.Rule
    let onChoose: () -> Void
    let onRemove: () -> Void

    @State private var matches = Answer<FolderMatches>()
    @State private var isExpanded = false

    var body: some View {
        let found = matches.isOfAnother ? nil : matches.value
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Image(systemName: rule.isPattern ? "asterisk.circle" : "folder")
                    .foregroundStyle(.secondary)
                if rule.isPattern {
                    // A form shows the title beside the field, where an example passes for the rule.
                    TextField("Pattern", text: $rule.folder, prompt: Text(verbatim: "~/Code/**/web-*"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.system(.callout, design: .monospaced))
                } else {
                    Text(rule.folder.isEmpty ? "Choose a folder…" : pacerShortPath(rule.folder))
                        .foregroundStyle(rule.folder.isEmpty ? .secondary : .primary)
                        .help(rule.folder)
                    Button("Choose…", action: onChoose).pacerDenseControl()
                }
                Spacer(minLength: 4)
                Button(role: .destructive, action: onRemove) {
                    Image(systemName: "minus.circle.fill").foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
            }
            preview(found?.names)
        }
        .padding(.vertical, 2)
        .reads($matches, on: [.projects], for: rule.folder) { try await FolderMatches($0, $1) }
    }

    @ViewBuilder
    private func preview(_ names: [String]?) -> some View {
        if rule.folder.trimmingCharacters(in: .whitespaces).isEmpty {
            Text(rule.isPattern ? "Type a pattern to preview matches." : "Pick a folder to see what it covers.")
                .font(.caption2).foregroundStyle(.tertiary)
        } else if let names, !names.isEmpty {
            VStack(alignment: .leading, spacing: 2) {
                Button {
                    withAnimation(.easeInOut(duration: 0.12)) { isExpanded.toggle() }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                        Text("\(names.count) project\(names.count == 1 ? "" : "s")")
                        Image(systemName: isExpanded ? "chevron.down" : "chevron.right").font(.system(size: 8))
                    }
                    .font(.caption2).foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                if isExpanded {
                    ForEach(names.prefix(40), id: \.self) { name in
                        Text(name)
                            .font(.caption2).foregroundStyle(.secondary)
                            .padding(.leading, 16)
                    }
                }
            }
        } else {
            Label(names == nil ? "looking…" : "no projects yet", systemImage: "circle")
                .font(.caption2).foregroundStyle(.tertiary)
        }
    }
}

private struct CollectionColorField: View {
    let name: String
    @Binding var hex: String?

    var body: some View {
        HStack(spacing: 8) {
            Text("Color").foregroundStyle(.secondary)
            Spacer()
            ForEach(Array(pacerColorPalette.enumerated()), id: \.offset) { _, color in
                let its = pacerHexString(from: color)
                Button { hex = its } label: {
                    Circle()
                        .fill(color)
                        .frame(width: 18, height: 18)
                        .overlay(
                            Circle().stroke(Color.primary.opacity(0.6), lineWidth: hex == its ? 2 : 0)
                                .padding(-2)
                        )
                }
                .buttonStyle(.plain)
            }
            ColorPicker("", selection: Binding(
                get: { pacerCollectionColor(seed: name, hex: hex) },
                set: { hex = pacerHexString(from: $0) }))
                .labelsHidden()
                .frame(width: 32)
                .help("Custom color")
            if hex != nil {
                Button { hex = nil } label: { Image(systemName: "arrow.uturn.backward") }
                    .buttonStyle(.borderless)
                    .pacerDenseControl()
                    .help("Reset to automatic color")
            }
        }
    }
}
