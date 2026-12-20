import AppKit
import SwiftUI

/// What the "Licenses" link in About opens: the notices that Sentry's, Sparkle's and the
/// engine's licences ask to travel with every copy (#774), one after the other in a plain,
/// selectable text. They are two files in the bundle, not one, because joining them would
/// take a build step that Xcode's script sandbox refuses; the join is made here, when the
/// window opens.
enum LicenseText {
    /// The libraries of the app (`App/Licenses/Libraries.txt`), then the engine's, which is
    /// `core/licenses.txt` copied in by project.yml (`Engine/licenses.txt`).
    static func load(bundle: Bundle = .main) -> String {
        let parts = [
            bundle.url(forResource: "Libraries", withExtension: "txt"),
            bundle.url(forResource: "licenses", withExtension: "txt", subdirectory: "Engine"),
        ]
        let texts = parts.compactMap { $0.flatMap { try? String(contentsOf: $0, encoding: .utf8) } }
        guard texts.count == parts.count else {
            // Said, not hidden: a copy without its notices is a build that went wrong.
            return "The licence texts are missing from this copy of Pacer. "
                + "They are in the source, at https://github.com/EricAndrechek/Pacer (core/licenses.txt "
                + "and App/Licenses/Libraries.txt).\n"
        }
        return texts.joined(separator: "\n\n\n")
    }
}

enum LicensesWindow {
    static let id = "licenses"
}

struct LicensesView: View {
    var body: some View {
        NoticesText().frame(minWidth: 520, minHeight: 360)
    }
}

/// An `NSTextView`: the texts are 130 kB, which SwiftUI's `Text` would lay out in full. They are
/// read once for each window, and not whenever something redraws it.
private struct NoticesText: NSViewRepresentable {
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.isSelectable = true
            view.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            view.textContainerInset = NSSize(width: 12, height: 12)
            view.string = LicenseText.load()
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {}
}
