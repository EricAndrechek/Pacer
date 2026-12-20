import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Opens `JoinProjectsSheet`, with the project to keep where that is known already.
struct JoinProjectsRequest: Identifiable, Equatable {
    let id = UUID()
    let target: String?
}

/// Several projects into one at once. A renamed folder often leaves some behind, and one by one that
/// is a dialog for each.
struct JoinProjectsSheet: View {
    let request: JoinProjectsRequest

    @State private var choices = Answer<ProjectChoices>()
    /// Nil until somebody picks one: then it is the one asked for, or the one used last.
    @State private var picked: String?
    @State private var chosen: Set<String> = []
    @State private var search = ""
    @State private var isSaving = false
    @State private var trouble: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let all = choices.value
        let target = picked ?? request.target ?? all?.all.first { !$0.isMissing }?.id ?? all?.all.first?.id
        VStack(alignment: .leading, spacing: 16) {
            header
            if let all, let target {
                targetPicker(all, target)
                sourceList(all, target)
            } else {
                if all != nil {
                    Text("No projects seen yet.").font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
            }
            if let trouble {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(.orange)
                        .imageScale(.small)
                    Text(trouble)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            footer(target)
        }
        // The one used last can be another one while somebody is checking the others.
        .onChange(of: target, initial: true) {
            if picked == nil { picked = target }
        }
        .padding(20)
        .frame(minWidth: 560, idealWidth: 620, minHeight: 480, idealHeight: 620)
        .reads($choices, on: [.usage, .projects, .settings], for: 0, atMostEvery: .seconds(10)) { daemon, _ in
            try await ProjectChoices(daemon)
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("Merge projects")
                .font(.title2)
                .fontWeight(.semibold)
            Text("Pick the project to keep, then check every old one that should fold into it. No data is changed, and each merge can be undone.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    // MARK: The one to keep

    private func targetPicker(_ all: ProjectChoices, _ target: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("Keep")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text("(the others will count for it)")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }
            PacerMinuteTimeline { now in
                Picker("Keep", selection: Binding(get: { target }, set: { pick($0) })) {
                    section("On disk", all.all.filter { !$0.isMissing }, now)
                    section("No longer on disk", all.all.filter(\.isMissing), now)
                }
                .labelsHidden()
            }
            if let it = all[target] {
                HStack(spacing: 6) {
                    OnDiskBadge(place: it.place)
                    Text(it.detail)
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    if it.isMissing {
                        Text("This folder is gone. Usually you want the new one.")
                            .font(.caption2)
                            .foregroundStyle(.orange)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func section(_ title: String, _ choices: [ProjectChoices.Choice], _ now: Date) -> some View {
        if !choices.isEmpty {
            Section(title) {
                ForEach(choices) { choice in
                    Text(choice.lastActive.map { "\(choice.name) — \(pacerRelative($0, now: now))" } ?? choice.name)
                        .tag(choice.id)
                }
            }
        }
    }

    private func pick(_ target: String) {
        picked = target
        chosen.remove(target)
    }

    // MARK: Those that fold into it

    private func sourceList(_ all: ProjectChoices, _ target: String) -> some View {
        let sources = all.sources(for: target, matching: search)
        let missing = all.sources(for: target).filter(\.isMissing)
        let areAllChosen = !sources.isEmpty && sources.allSatisfy { chosen.contains($0.id) }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text("Fold into it")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text("(folders that are gone first; these are usually the old or renamed ones)")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                if !chosen.isEmpty {
                    Button("Clear") { chosen = [] }
                        .buttonStyle(.link)
                        .pacerDenseControl()
                }
                if !sources.isEmpty {
                    Button(areAllChosen ? "Deselect filtered" : "Select filtered") {
                        if areAllChosen {
                            chosen.subtract(sources.map(\.id))
                        } else {
                            chosen.formUnion(sources.map(\.id))
                        }
                    }
                    .buttonStyle(.link)
                    .pacerDenseControl()
                }
            }
            if !missing.isEmpty {
                Button {
                    chosen.formUnion(missing.map(\.id))
                } label: {
                    Label(missing.count == 1 ? "Select the missing folder" : "Select all \(missing.count) missing folders",
                          systemImage: "folder.badge.questionmark")
                        .font(.caption)
                }
                .buttonStyle(.link)
                .pacerDenseControl()
            }
            TextField("Filter by path or name", text: $search)
                .textFieldStyle(.roundedBorder)
                .pacerDenseControl()
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if sources.isEmpty {
                        Text(search.isEmpty ? "No other projects to merge." : "No projects match \u{201C}\(search)\u{201D}.")
                            .font(.caption)
                            .foregroundStyle(.tertiary)
                            .padding(.vertical, 12)
                            .frame(maxWidth: .infinity, alignment: .center)
                    }
                    ForEach(sources) { source in
                        SourceRow(choice: source, isChosen: chosen.contains(source.id)) {
                            if chosen.remove(source.id) == nil { chosen.insert(source.id) }
                        }
                        if source.id != sources.last?.id { Divider().opacity(0.3) }
                    }
                }
            }
            .frame(minHeight: 220)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(Color.primary.opacity(0.03))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(Color.primary.opacity(0.06), lineWidth: 1)
            )
        }
    }

    // MARK: Saving

    private func footer(_ target: String?) -> some View {
        let title = chosen.isEmpty ? "Merge" : "Merge \(chosen.count) project\(chosen.count == 1 ? "" : "s")"
        return HStack {
            Spacer()
            Button("Cancel", role: .cancel) { dismiss() }
                .keyboardShortcut(.cancelAction)
            Button(title) { if let target { save(into: target) } }
                .keyboardShortcut(.defaultAction)
                .disabled(target == nil || chosen.isEmpty || isSaving)
                .buttonStyle(.borderedProminent)
        }
    }

    /// Where one fails, those before it are merged and the others stay checked.
    private func save(into target: String) {
        isSaving = true
        trouble = nil
        Task {
            for source in chosen.sorted() {
                trouble = await CoreFeed.shared.client.trying { try await $0.join(source, to: target) }
                if trouble != nil { break }
                chosen.remove(source)
            }
            isSaving = false
            if trouble == nil { dismiss() }
        }
    }
}

private struct SourceRow: View {
    let choice: ProjectChoices.Choice
    let isChosen: Bool
    let onToggle: () -> Void

    var body: some View {
        Button(action: onToggle) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: isChosen ? "checkmark.square.fill" : "square")
                    .foregroundStyle(isChosen ? Color.accentColor : Color.secondary)
                    .imageScale(.medium)
                    .padding(.top, 1)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(choice.name)
                            .font(.callout)
                            .foregroundStyle(.primary)
                        OnDiskBadge(place: choice.place)
                        if let lastActive = choice.lastActive {
                            PacerMinuteTimeline { now in
                                Text(pacerRelative(lastActive, now: now))
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    Text(choice.detail)
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer()
            }
            .padding(.vertical, 6)
            .padding(.horizontal, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// Whether a project's folder is there, which tells an old one from the one that people work in now.
private struct OnDiskBadge: View {
    let place: ProjectPlace?

    var body: some View {
        if let place {
            let isThere = place != .missing
            HStack(spacing: 3) {
                Image(systemName: isThere ? "folder.fill" : "folder.badge.questionmark")
                    .font(.system(size: 9))
                Text(isThere ? "on disk" : "missing")
                    .font(.system(size: 10, weight: .medium))
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .foregroundStyle(isThere ? Color.secondary : Color.orange)
            .background(Capsule().fill(isThere ? Color.secondary.opacity(0.12) : Color.orange.opacity(0.16)))
            .accessibilityLabel(isThere ? "On disk" : "No longer on disk")
        }
    }
}
