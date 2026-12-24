import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Tracked uppercase label above a group of related cards. Mirrors the sidebar's `SidebarSection`
/// style at a slightly larger 12pt so it reads cleanly across the wider detail pane while still
/// sitting quieter than the card titles below it.
struct SettingsSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    init(_ title: String, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            Text(title.uppercased())
                .font(.system(size: 12, weight: .semibold))
                .tracking(0.6)
                .foregroundStyle(.secondary)
                .padding(.leading, 4)
                .padding(.bottom, -4)
            content()
        }
    }
}

/// Two-column row for "Label: Control" pairs inside a PacerCard. Mirrors macOS Form's
/// leading-aligned label / trailing-aligned control layout, but inside our card surface so the
/// visual stays consistent with the rest of the app.
struct LabeledControlRow<Control: View>: View {
    let label: String
    @ViewBuilder let control: () -> Control

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
                .foregroundStyle(.primary)
            Spacer(minLength: 16)
            control()
        }
    }
}

/// Something that the person has to do, with the button that gets them there.
struct NeedsYouLine: View {
    let text: String
    var button: String?
    var action: () -> Void = {}

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
            Text(text)
                .font(.caption)
                .fixedSize(horizontal: false, vertical: true)
            if let button {
                Button(button, action: action)
                    .pacerDenseControl()
            }
        }
    }
}

/// Why something was not saved or not done. Nothing where it was.
struct TroubleLine: View {
    let text: AttributedString?

    init(text: String?) { self.text = text.map { AttributedString($0) } }
    /// What the engine said, with its code drawn as code.
    init(sentence: EngineSentence?) { text = sentence?.styled }

    var body: some View {
        if let text {
            Text(text)
                .font(.caption)
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A dot and what it stands for.
struct StatusLine: View {
    let color: Color
    let text: String
    var textColor = Color.secondary

    var body: some View {
        HStack(spacing: 8) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(text)
                .font(.caption)
                .foregroundStyle(textColor)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Path label + trailing action button. Path text truncates at the middle so the user can always
/// see both the home-directory prefix and the leaf filename.
struct PathRow: View {
    let path: String
    let button: String
    let action: () -> Void

    var body: some View {
        HStack {
            Text(path)
                .font(.system(.caption, design: .monospaced))
                .lineLimit(1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .foregroundStyle(.secondary)
            Spacer()
            Button(button, action: action)
        }
    }
}

/// Click anywhere off a text field to dismiss its focus ring.
struct DismissFocusOnOutsideClick: ViewModifier {
    @State private var monitor: Any?

    func body(content: Content) -> some View {
        content
            .onAppear {
                guard monitor == nil else { return }
                monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown]) { event in
                    guard let window = event.window else { return event }
                    let hit = window.contentView?.hitTest(event.locationInWindow)
                    // The field editor of a focused NSTextField is an NSTextView.
                    if !(hit is NSTextView) {
                        window.makeFirstResponder(nil)
                    }
                    return event
                }
            }
            .onDisappear {
                if let monitor { NSEvent.removeMonitor(monitor) }
                monitor = nil
            }
    }
}

extension View {
    /// Re-read what this view shows from the App Group defaults after each write to the store, off
    /// the main thread and coalesced, applying the answer on the main actor (AGENTS.md, "An
    /// observer of `UserDefaults.didChangeNotification`…", #505).
    ///
    /// The notification fires on every write to the store, the telemetry send budget's included,
    /// and on the writer's thread: reading keys there and setting `@State` from it was a read per
    /// write on whatever thread wrote, and a read back can be a `cfprefsd` round trip (PACER-1S).
    func onAppGroupDefaultsChange<Value: Sendable>(
        read: @escaping @Sendable () -> Value,
        apply: @escaping @MainActor (Value) -> Void
    ) -> some View {
        modifier(AppGroupDefaultsChange(read: read, apply: apply))
    }

    /// When Pacer comes to the front, as after System Settings.
    func onReturn(_ look: @escaping () -> Void) -> some View {
        onAppear(perform: look)
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in look() }
    }
}

private struct AppGroupDefaultsChange<Value: Sendable>: ViewModifier {
    let read: @Sendable () -> Value
    let apply: @MainActor (Value) -> Void
    @State private var coalesced: CoalescedRead<Value>?

    func body(content: Content) -> some View {
        content
            .onAppear {
                if coalesced == nil { coalesced = CoalescedRead(read: read, apply: apply) }
            }
            // `receive(on:)` hops without making the writer wait for main.
            .onReceive(NotificationCenter.default
                .publisher(for: UserDefaults.didChangeNotification, object: PacerSettings.store)
                .receive(on: DispatchQueue.main)) { _ in
                    MainThreadTrail.mark("defaults change")
                    coalesced?.request()
                }
    }
}
