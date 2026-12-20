import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The plugin that has agents wait at a limit, and the copy of a skill that 0.9 had in its place.
struct ClaudeSkillCard: View {
    /// For a picture, where nothing of this Mac is looked at.
    var sample: SkillLine?

    @Environment(\.openWindow) private var openWindow
    @State private var found: SkillLine?
    @State private var trouble: String?
    @State private var asksToRemove = false

    var body: some View {
        let line = sample ?? found
        PacerCard("Agents at a limit", content: {
            VStack(alignment: .leading, spacing: 14) {
                StatusLine(color: line?.color ?? .secondary, text: line?.text ?? "Checking…")
                if line?.hasOldCopy == true {
                    Divider().opacity(0.4)
                    HStack(spacing: 8) {
                        Text("The copy that Pacer 0.9 put in `~/.claude/skills/pacer` is still there.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("Remove Copy…") { asksToRemove = true }.pacerDenseControl()
                    }
                }
                TroubleLine(text: trouble)
                HStack {
                    Spacer(minLength: 8)
                    Button("Change…") { openWindow(id: SetupWindow.id) }.pacerDenseControl()
                }
            }
        }, footer: {
            Text("A plugin for Claude Code. With it, long runs stop cleanly before a limit and go on when there is room again. The window that changes it shows first what it writes into `~/.claude/settings.json`.")
        })
        .onReturn(look)
        .alert("Remove the copy of the skill?", isPresented: $asksToRemove) {
            Button("Remove", role: .destructive, action: removeCopy)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Only what Pacer put in ~/.claude/skills/pacer goes. A line in your CLAUDE.md that names a file in it leads nowhere afterwards.")
        }
    }

    private func look() {
        guard !LaunchMode.isDiagnosticRun else { return }
        Task {
            let old = await Task.detached { OldSkill().hasCopy }.value
            do {
                // What it would change is of no interest here, only how things are.
                let now = try await MacSetup.program.lookAtSetup(for: SetupWish(limits: true, agents: true, requests: true))
                found = SkillLine(now, hasOldCopy: old)
            } catch {
                trouble = (error as? PacerProgramError)?.sentence ?? error.localizedDescription
            }
        }
    }

    private func removeCopy() {
        trouble = nil
        Task {
            do {
                try await Task.detached { try OldSkill().removeCopy() }.value
            } catch {
                trouble = "Could not remove it: \(error.localizedDescription)"
            }
            look()
        }
    }
}

// MARK: - The command

/// Puts `pacer` on the PATH, and takes it away.
struct CommandLineCard: View {
    /// For a picture, where nothing of this Mac is looked at.
    var sample: CommandLink.State?

    @State private var found: CommandLink.State?
    /// Where the link is or would go, and whether that asks for a password: looked at when the
    /// card shows and after a change, not at each draw, as it reads files.
    @State private var folder = "/usr/local/bin"
    @State private var needsPassword = false
    @State private var failure: String?
    @State private var isBusy = false
    /// What waits on the heads-up before macOS's password dialog.
    @State private var pending: Change?

    private enum Change: Identifiable {
        case install, remove
        var id: Self { self }
    }

    private let link = CommandLink.ofTheApp()

    private var state: CommandLink.State? { sample ?? found }

    var body: some View {
        PacerCard("Command line", content: {
            VStack(alignment: .leading, spacing: 14) {
                StatusLine(color: dotColor, text: statusText)
                TroubleLine(text: failure)
                HStack(spacing: 8) {
                    Spacer(minLength: 8)
                    if state == .on {
                        Button("Remove") { begin(.remove) }
                            .pacerDenseControl()
                            .disabled(isBusy)
                    }
                    if state == .off {
                        Button("Install") { begin(.install) }
                            .pacerDenseControl()
                            .disabled(isBusy)
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text(needsPassword
                     ? "Puts `pacer` in \(folder) so it runs in any terminal. Asks once for an administrator password."
                     : "Puts `pacer` in \(folder) so it runs in any terminal.")
                Text("pacer report")
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
            }
        })
        .onReturn { if !LaunchMode.isDiagnosticRun { look() } }
        // macOS's dialog for a privileged script says it cannot verify the script is free of
        // malware, for any app that runs one (VS Code's "Install 'code' command" included). Said
        // here first, so it is expected rather than alarming.
        .alert(pending == .remove ? "Remove pacer from \(folder)?" : "Install pacer in \(folder)?",
               isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
               presenting: pending) { change in
            Button("Continue") { run(change) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("macOS will ask for your administrator password and say it cannot verify the script. The script only adds or removes the link \(folder)/pacer.")
        }
    }

    private var dotColor: Color {
        switch state {
        case .on, .homebrew: .green
        case .taken: .red
        case .off, nil: .secondary
        }
    }

    private var statusText: String {
        switch state {
        case nil: "Checking…"
        case .off: "Not on your PATH."
        case .on: "Installed · \(folder)/pacer"
        case .homebrew(let path): "Installed by Homebrew · \(path)"
        case .taken(let path): "Another pacer is at \(path). Pacer will not replace it."
        }
    }

    private func begin(_ change: Change) {
        if needsPassword { pending = change } else { run(change) }
    }

    private func look() {
        found = link.state()
        folder = link.folderWords
        needsPassword = link.needsPassword
    }

    /// Off the main thread: the password dialog can stay up for as long as the person likes.
    private func run(_ change: Change) {
        isBusy = true
        failure = nil
        Task {
            do { try await PacerCommand.put(change == .install) } catch {
                failure = (error as? SetupTrouble)?.sentence ?? error.localizedDescription
            }
            isBusy = false
            look()
        }
    }
}
