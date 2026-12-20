import AppKit
import PacerClient
import PacerCore
import PacerFeed
import SwiftUI

/// File → Export…: where the file goes, and what became of it. What is in it is `UsageExport`.
@MainActor
enum CSVExporter {
    static func run(_ export: UsageExport) {
        // What the window shows, as when the person chose to export it: a file of all accounts
        // beside a window of one would be a silent change of subject.
        let account = UsageScope.shared.accountId
        let panel = NSSavePanel()
        panel.nameFieldStringValue = export.fileName
        panel.allowedContentTypes = [.commaSeparatedText]
        panel.canCreateDirectories = true
        panel.title = "Export Pacer data"
        panel.message = "Choose where to save the CSV."
        guard panel.runModal() == .OK, let file = panel.url else { return }
        Task {
            do {
                try await export.save(to: file, of: account, from: CoreFeed.shared.client)
                Analytics.capture(.exportUsed(export.flavor))
                // Reveal in Finder so the user can confirm the export
                // landed and grab it without re-navigating to wherever they
                // saved it. Matches the post-save behavior of most native
                // macOS export flows (Numbers, Preview, Pages).
                NSWorkspace.shared.activateFileViewerSelecting([file])
            } catch let error as PacerClientError {
                present(error.whyNoAnswer)
            } catch {
                present("Couldn't write file: \(error.localizedDescription)")
            }
        }
    }

    private static func present(_ message: String) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Export failed"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}

private extension UsageExport {
    var flavor: AnalyticsEvent.ExportFlavor {
        switch self {
        case .dailyTotals: .dailyTotalsCSV
        case .dailyByModel: .dailyByModelCSV
        case .projectTotals: .projectTotalsCSV
        }
    }
}

/// The items of the File menu. A view of its own, as it has to read whether the engine answers:
/// without it there is nothing to export.
struct ExportCommands: View {
    private var isSilent: Bool {
        if case .silent = CoreFeed.shared.engine { true } else { false }
    }

    var body: some View {
        Group {
            Button("Export Daily Totals…") { CSVExporter.run(.dailyTotals) }
                .keyboardShortcut("e", modifiers: [.command, .shift])
            Button("Export Daily by Model…") { CSVExporter.run(.dailyByModel) }
            Button("Export Project Totals…") { CSVExporter.run(.projectTotals) }
        }
        .disabled(isSilent)
    }
}
