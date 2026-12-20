import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Where joining projects went.
struct ProjectAliasesPointerCard: View {
    var body: some View {
        PacerCard("Project aliases", content: {
            HStack(spacing: 12) {
                Text("Merge renamed folders, sibling worktrees, and cross-machine paths into one project.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 12)
                Button("Open in Projects") { DashboardWindow.request.tab = .projects }
                    .pacerDenseControl()
            }
        }, footer: {
            Text("Managed from the Projects tab now — pick a time range and open **Aliases…** in the page header.")
        })
    }
}

// MARK: - Storage

/// What Pacer takes on the disk, and what an older Pacer left there.
struct StorageCard: View {
    struct Sample {
        let store: Store
        let logs, old: Int64
    }

    /// For a picture, where nothing of this Mac is looked at.
    var sample: Sample?

    @State private var store = Answer<Store>()
    @State private var logs: Int64?
    @State private var old: Int64?
    @State private var asksToFree = false
    @State private var trouble: String?

    var body: some View {
        let now = sample?.store ?? store.value
        let logs = sample?.logs ?? logs
        let old = sample?.old ?? old
        let intake = MacSetup.intake
        PacerCard("Storage", content: {
            if let now {
                VStack(alignment: .leading, spacing: 10) {
                    StorageRow(label: "Pacer database", bytes: now.bytes)
                    if let logs { StorageRow(label: "Pacer logs", bytes: logs) }
                    if let transcripts = now.transcripts {
                        Divider()
                        StorageRow(label: "Claude Code logs", bytes: transcripts.bytes,
                                   detail: "\(transcripts.files.formatted()) file\(transcripts.files == 1 ? "" : "s")")
                    }
                    if let old {
                        Divider()
                        OldHistoryRow(line: OldHistoryLine(now, bytes: old, trouble: intake.trouble)) {
                            asksToFree = true
                        } tryAgain: {
                            intake.tryAgain()
                        }
                    }
                    TroubleLine(text: trouble)
                }
            } else if store.trouble != nil {
                Text("Couldn't measure storage.")
                    .foregroundStyle(.secondary)
            } else {
                HStack(spacing: 8) {
                    ProgressView().pacerDenseControl()
                    Text("Measuring…").foregroundStyle(.secondary)
                }
            }
        }, footer: {
            Text("Pacer's database is the usage history it derives from Claude Code's logs — both stay on your Mac. The Claude Code logs are the raw transcripts Pacer reads; it never modifies or deletes them.")
        })
        .reads($store, on: [.usage], for: intake.store?.imported, atMostEvery: .seconds(30)) { daemon, _ in
            try await daemon.store()
        }
        .onAppear(perform: measure)
        .alert("Delete the history that Pacer kept before?", isPresented: $asksToFree) {
            Button("Delete", role: .destructive, action: free)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text((now?.imported?.left ?? []).isEmpty
                 ? "All of it is in the new database, and Pacer has compared the two. Nothing reads the old files any more. This cannot be undone."
                 : "All the usage is in the new database, and Pacer has compared the two. What is listed as not taken over can only be looked up in the old files. This cannot be undone.")
        }
    }

    private func measure() {
        guard !LaunchMode.isDiagnosticRun else { return }
        Task {
            (logs, old) = await Task.detached(priority: .utility) {
                (FolderSize.of(LogsCard.folder), OldHistory.ofThisMac?.bytes())
            }.value
        }
    }

    private func free() {
        trouble = nil
        Task {
            do {
                try await Task.detached { try OldHistory.ofThisMac?.delete() }.value
            } catch {
                trouble = "Could not delete it: \(error.localizedDescription)"
            }
            measure()
        }
    }
}

private struct OldHistoryRow: View {
    let line: OldHistoryLine
    let free: () -> Void
    let tryAgain: () -> Void

    var body: some View {
        HStack(alignment: line.left.isEmpty ? .center : .top, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text("History from before Pacer 1.0")
                Text(line.text)
                    .font(.caption)
                    .foregroundStyle(line.needsYou ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
                    .fixedSize(horizontal: false, vertical: true)
                ForEach(line.left, id: \.self) { left in
                    Text("• \(left)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 16)
            switch line.offer {
            case .free: Button("Free This Space…", action: free).pacerDenseControl()
            case .tryAgain: Button("Try Again", action: tryAgain).pacerDenseControl()
            case nil: EmptyView()
            }
            Text(pacerBytes(line.bytes))
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
    }
}

/// One "label … size" line. Optional `detail` sits quietly after the label (e.g. a file count).
private struct StorageRow: View {
    let label: String
    let bytes: Int64
    var detail: String?

    var body: some View {
        HStack(spacing: 8) {
            Text(label).foregroundStyle(.primary)
            if let detail {
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 16)
            Text(pacerBytes(bytes))
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
    }
}

// MARK: - Where things are

struct DatabaseCard: View {
    private let folder = URL(filePath: CoreFeed.socket).deletingLastPathComponent()

    var body: some View {
        PacerCard("Database") {
            PathRow(path: folder.path, button: "Show in Finder") {
                NSWorkspace.shared.activateFileViewerSelecting([folder.appending(path: "store.sqlite")])
            }
        }
    }
}

struct LogsCard: View {
    nonisolated static let folder = URL.homeDirectory.appending(path: "Library/Logs/Pacer")

    var body: some View {
        PacerCard("Logs") {
            PathRow(path: Self.folder.path, button: "Open in Finder") { NSWorkspace.shared.open(Self.folder) }
        }
    }
}
