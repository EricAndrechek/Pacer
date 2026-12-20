import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What Pacer puts into Claude Code's settings, with a switch for each thing. One that is pressed
/// shows what it writes, and only the button below that writes it.
struct ClaudeCodeCard: View {
    /// Whether macOS keeps the engine running. Nil until it was asked.
    var inBackground: Bool?
    /// For a picture, where nothing of this Mac is looked at.
    var sample: ClaudeCodeLines?

    @State private var switches = ClaudeCodeSwitches(tools: MacSetup.claudeCode)
    @State private var trouble: String?
    @State private var asksToRemove = false

    var body: some View {
        let lines = sample ?? switches.lines(inBackground: inBackground)
        let question = switches.question
        PacerCard("Claude Code", content: {
            VStack(alignment: .leading, spacing: 14) {
                if let lines {
                    ForEach(lines.rows) { row in
                        ClaudeCodeRow(row: row) { on in Task { await switches.turn(row.part, on) } }
                            .popover(isPresented: asks(question, row.part), arrowEdge: .bottom) { answer(question) }
                    }
                    if lines.isOutOfDate { outOfDate(question) }
                    if lines.hasOldCopy { oldCopy }
                } else if switches.trouble == nil {
                    StatusLine(color: .secondary, text: "Checking…")
                }
                TroubleLine(text: trouble ?? switches.trouble)
            }
        }, footer: {
            Text("Each is a few lines in `~/.claude/settings.json`. You see them before they are written, and they hold from your next Claude Code session on.")
        })
        .onReturn(look)
        .alert("Remove the copy of the skill?", isPresented: $asksToRemove) {
            Button("Remove", role: .destructive, action: removeCopy)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Only what Pacer put in ~/.claude/skills/pacer goes. A line in your CLAUDE.md that names a file in it leads nowhere afterwards.")
        }
    }

    private func outOfDate(_ question: ClaudeCodeSwitches.Question?) -> some View {
        HStack(spacing: 8) {
            Text("Some of it is not as this Pacer would write it.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Show What Changes…") { Task { await switches.putRight() } }
                .pacerDenseControl()
                .popover(isPresented: asks(question, nil), arrowEdge: .bottom) { answer(question) }
        }
    }

    @ViewBuilder
    private var oldCopy: some View {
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

    // MARK: - What would be written

    /// Closed by a click beside it, it is a no.
    private func asks(_ question: ClaudeCodeSwitches.Question?, _ part: ClaudeCodePart?) -> Binding<Bool> {
        Binding(get: { question.map { $0.part == part } ?? false }, set: { if !$0 { switches.cancel() } })
    }

    @ViewBuilder
    private func answer(_ question: ClaudeCodeSwitches.Question?) -> some View {
        if let question {
            ClaudeCodeQuestion(changes: question.changes, yes: question.yes, isNew: question.isNew,
                               write: { Task { await switches.write() } }, cancel: switches.cancel)
        }
    }

    // MARK: -

    private func look() {
        guard !LaunchMode.isDiagnosticRun else { return }
        Task { await switches.look() }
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

private struct ClaudeCodeRow: View {
    let row: ClaudeCodeLines.Row
    let turn: (Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 8) {
                Toggle(row.title, isOn: Binding(get: { row.isOn }, set: { turn($0) })).disabled(!row.canChange)
                if row.isBusy { ProgressView().controlSize(.mini) }
            }
            Text(row.detail)
                .font(.caption)
                .foregroundStyle(row.needsYou ? AnyShapeStyle(Color.needsYou) : AnyShapeStyle(.secondary))
                .fixedSize(horizontal: false, vertical: true)
                // Below the words of the switch, and not its box.
                .padding(.leading, 20)
        }
    }
}

/// The lines that go into Claude Code's settings and out of them, and the button that writes them.
struct ClaudeCodeQuestion: View {
    let changes: SetupChanges
    /// Nil where the person can only write it themselves.
    let yes: String?
    var isNew = false
    var write: () -> Void = {}
    var cancel: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if isNew {
                Text("Claude Code's settings have changed meanwhile, so this is what it takes now.")
                    .font(.system(size: 12))
                    .foregroundStyle(Color.needsYou)
                    .padding([.horizontal, .top], 16)
            }
            SetupChangesView(changes: changes)
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button(yes == nil ? "Close" : "Cancel", action: cancel).keyboardShortcut(.cancelAction)
                if let yes { Button(yes, action: write).keyboardShortcut(.defaultAction) }
            }
            .padding([.horizontal, .bottom], 16)
        }
        .frame(width: 420)
    }
}
