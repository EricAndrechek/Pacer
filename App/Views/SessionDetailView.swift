import AppKit
import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The detail of a session, opened from the sessions of a day or of a project.
struct SessionDetailView: View {
    let id: String
    /// What its project is called, which is in the title before anything is known.
    let project: String

    @State private var session = Answer<SessionUsed?>()
    @State private var transcript: URL?

    var body: some View {
        // Read here and captured, not read inside the frame's stored closures (AGENTS.md).
        let session = self.session, transcript = self.transcript
        PacerModalContent(
            title: (session.shown ?? nil)?.model ?? "Session",
            subtitle: "\(id.prefix(13)) · \(project)",
            minWidth: 540, idealWidth: 620, minHeight: 460, idealHeight: 560,
            trailing: {
                if let transcript {
                    PacerModalIconButton(
                        systemName: "doc.text.magnifyingglass", help: "Reveal transcript in Finder",
                        accessibilityLabel: "Reveal transcript"
                    ) { NSWorkspace.shared.activateFileViewerSelecting([transcript]) }
                    PacerModalIconButton(
                        systemName: "doc.plaintext", help: "Open JSONL transcript",
                        accessibilityLabel: "Open transcript"
                    ) { NSWorkspace.shared.open(transcript) }
                }
            }
        ) {
            switch session.shown {
            case .some(.some(let found)):
                Group {
                    summary(found)
                    tokens(found.used.tokens)
                    details(found)
                }
                .opacity(session.isOfAnother ? 0.5 : 1)
            case .some(.none): notFound
            case .none: FirstAnswer(trouble: session.trouble)
            }
        }
        .reads($session, on: [.usage, .sessions, .accounts, .projects],
               for: SessionUsed.Question(account: UsageScope.shared.accountId, session: id)) {
            try await SessionUsed.read($0, $1)
        }
        .task(id: id) { self.transcript = await Self.transcript(of: id) }
    }

    /// It may be one that the account used nothing in.
    private var notFound: some View {
        VStack(spacing: 8) {
            Image(systemName: "questionmark.folder")
                .font(.largeTitle)
                .foregroundStyle(.secondary)
            Text("Session not found")
                .font(.headline)
            Text(id)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
    }

    private func summary(_ session: SessionUsed) -> some View {
        let columns = Array(repeating: GridItem(.flexible(), spacing: 16, alignment: .topLeading), count: 4)
        let cost = session.used.total, tokens = session.used.tokens.all
        return PacerCard("Summary") {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 12) {
                MetricTile(value: pacerCost(cost), label: "cost", size: .hero,
                           pricePending: session.pricePendingModels, tooltip: pacerCostExact(cost))
                MetricTile(value: pacerTokens(tokens), label: "tokens", tooltip: pacerTokensExact(tokens))
                MetricTile(value: session.model, label: "top model", size: .compact)
                MetricTile(
                    value: pacerSessionDuration(session.lastAt.timeIntervalSince(session.firstAt)),
                    label: "duration", size: .compact,
                    tooltip: "\(pacerRelativeExact(session.firstAt)) → \(pacerRelativeExact(session.lastAt))")
            }
        }
    }

    private func tokens(_ used: TokenBreakdown) -> some View {
        PacerCard("Tokens") {
            VStack(alignment: .leading, spacing: 8) {
                row("Input", used.inputTokens, "uncached prompt bytes")
                row("Output", used.outputTokens, "model response bytes")
                row("Cache read", used.cacheReadTokens, "served from prompt cache")
                row("Cache write 5m", used.cacheCreation5mTokens, "created in 5-minute tier")
                if used.cacheCreation1hTokens > 0 {
                    row("Cache write 1h", used.cacheCreation1hTokens, "created in 1-hour tier (priced higher)")
                }
            }
        }
    }

    private func row(_ label: String, _ count: Int64, _ hint: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 1) {
                Text(label)
                    .font(.system(size: 12, weight: .medium))
                Text(hint)
                    .font(.system(size: 10))
                    .foregroundStyle(.tertiary)
            }
            Spacer(minLength: 8)
            Text(pacerTokens(count)).help(pacerTokensExact(count))
                .font(.system(size: 13, weight: .semibold, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(count > 0 ? .primary : .tertiary)
        }
    }

    private func details(_ session: SessionUsed) -> some View {
        PacerCard("Details") {
            VStack(alignment: .leading, spacing: 10) {
                if let name = session.name { detail("Name", name) }
                detail("First seen", session.firstAt.formatted(date: .abbreviated, time: .shortened))
                detail("Last seen", session.lastAt.formatted(date: .abbreviated, time: .shortened))
                if let client = session.client { detail(session.agent, client) }
                detail("Project path", session.place ?? Usage.unknown, monospaced: true)
                detail("Session ID", id, monospaced: true)
                    .textSelection(.enabled)
            }
        }
    }

    private func detail(_ label: String, _ value: String, monospaced: Bool = false) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 100, alignment: .leading)
            Text(value)
                .font(monospaced ? .system(size: 11, design: .monospaced) : .system(size: 12))
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
        }
    }

    /// Claude Code's file of it, only to show where it is. A session that a worktree began is in
    /// another folder than its project's, so all of them are looked at for the name.
    private static func transcript(of id: String) async -> URL? {
        await Task.detached {
            let files = FileManager.default
            let projects = files.homeDirectoryForCurrentUser.appending(path: ".claude/projects")
            let folders = try? files.contentsOfDirectory(at: projects, includingPropertiesForKeys: nil)
            return folders?.lazy.map { $0.appending(path: "\(id).jsonl") }
                .first { files.fileExists(atPath: $0.path) }
        }.value
    }
}
