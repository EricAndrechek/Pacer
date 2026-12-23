import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Where Pacer's numbers come from, how each of them is doing, and what Pacer may ask for itself.
struct SourcesCard: View {
    /// For a picture, where no program is run.
    var sample: SourceLines?

    @State private var found: SourceLines?
    @State private var isLooking = false
    @State private var trouble: String?
    @State private var read = Answer<SaidSettings>()
    @State private var edits = SettingEdits.ofTheApp()

    var body: some View {
        let settings = read.value
        let limitsOn = edits.isOn(.onlineLimits, in: settings)
        PacerCard("Sources", content: {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach((sample ?? found)?.lines ?? []) { SourceRow(line: $0) }
                }
                if isLooking {
                    HStack(spacing: 8) {
                        ProgressView().pacerDenseControl()
                        Text("Looking…").foregroundStyle(.secondary)
                    }
                }
                TroubleLine(text: trouble)
                HStack(spacing: 8) {
                    Spacer(minLength: 8)
                    Button("Look Again", action: look).pacerDenseControl().disabled(isLooking)
                }
                DesktopFolderRows(value: edits.value(.desktopFolders, in: settings),
                                  trouble: edits.trouble(of: "desktop.folders")) {
                    edits.set(.desktopFolders, to: $0)
                }
                .disabled(settings == nil)
                Divider().opacity(0.4)
                VStack(alignment: .leading, spacing: 12) {
                    Toggle("Ask Anthropic for your limits", isOn: switched(.onlineLimits, settings))
                    Toggle("Read Claude Code's login from the keychain for it", isOn: switched(.onlineKeychain, settings))
                        .disabled(!limitsOn)
                    Toggle("Get new prices", isOn: switched(.onlinePrices, settings))
                    TroubleLine(text: edits.trouble(of: "online.limits", "online.keychain", "online.prices"))
                }
                .disabled(settings == nil)
            }
        }, footer: {
            Text("Pacer counts from what Claude Code writes on this Mac. Limits come from your sessions, through a small plugin in Claude Code, and from Anthropic, which Pacer asks with Claude Code's own login. It never renews or changes that login.")
        })
        .reads($read, on: [.settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in try await daemon.settings() }
        .onAppear { if found == nil { look() } }
    }

    private func switched(_ name: SettingName, _ settings: SaidSettings?) -> Binding<Bool> {
        Binding(get: { edits.isOn(name, in: settings) }, set: { edits.turn(name, $0, in: settings) })
    }

    private func look() {
        guard !LaunchMode.isDiagnosticRun, !isLooking else { return }
        isLooking = true
        trouble = nil
        Task {
            do {
                let answer = try await MacSetup.program.doctor()
                // Without names the lines are still right, with the doctor's words for them.
                let accounts = (try? await CoreFeed.shared.client.accounts().accounts) ?? []
                found = SourceLines(answer, accounts: accounts)
            } catch {
                trouble = (error as? PacerProgramError)?.sentence ?? error.localizedDescription
            }
            isLooking = false
        }
    }
}

private struct SourceRow: View {
    let line: SourceLines.Line

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(line.title)
                .frame(width: 150, alignment: .leading)
            Circle().fill(color).frame(width: 8, height: 8)
            VStack(alignment: .leading, spacing: 4) {
                Text(line.text)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if line.isForSetup { Text("“Claude Code”, under Integrations, puts it right.").font(.caption) }
                ForEach(line.commands, id: \.self) { command in
                    Text(command)
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            Spacer(minLength: 0)
        }
    }

    private var color: Color {
        switch line.state {
        case .ok: .green
        case .note: .secondary
        case .todo, .unknown: .orange
        }
    }
}

/// A Claude Desktop started with a data folder of its own is found only by being named here, as in
/// 0.9: each one a row that can be taken out, and a field for another.
private struct DesktopFolderRows: View {
    let value: JSON?
    let trouble: String?
    let write: (JSON?) -> Void

    @State private var isAdding = false
    @State private var draft = ""
    @State private var refused = false

    var body: some View {
        let folders = DesktopFolders.folders(value)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(folders, id: \.self) { folder in
                HStack(spacing: 8) {
                    Image(systemName: "desktopcomputer")
                        .foregroundStyle(.secondary).font(.system(size: 11))
                    Text(folder)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1).truncationMode(.middle)
                        .help(folder)
                    Spacer(minLength: 8)
                    Button {
                        write(DesktopFolders.removing(folder, from: value))
                    } label: {
                        Image(systemName: "minus.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("Stop counting this folder")
                }
            }
            if isAdding {
                HStack(spacing: 8) {
                    TextField("Desktop data folder, e.g. ~/ClaudeWork", text: $draft)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 11))
                        .onSubmit(add)
                    Button("Add", action: add)
                        .pacerDenseControl()
                        .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
                    Button("Cancel") { isAdding = false; draft = ""; refused = false }
                        .pacerDenseControl()
                }
                if refused { TroubleLine(text: "A whole path: one that starts with / or ~.") }
            } else {
                Button("Add a Desktop folder…") { isAdding = true }
                    .buttonStyle(.link)
                    .font(.caption)
                    .help("A Claude Desktop started with its own data folder is counted once that folder is named here.")
            }
            TroubleLine(text: trouble)
        }
    }

    private func add() {
        guard let path = DesktopFolders.path(typed: draft) else { refused = true; return }
        write(DesktopFolders.adding(path, to: value))
        draft = ""
        refused = false
        isAdding = false
    }
}
