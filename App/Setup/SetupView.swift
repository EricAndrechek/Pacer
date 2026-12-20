import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The screen that sets Pacer up, as in docs/setup-screen.png. It draws a `SetupScreen` and decides
/// nothing.
struct SetupView: View {
    struct Actions {
        var choose: (SetupPart, Bool) -> Void = { _, _ in }
        var press: (SetupScreen.Button) -> Void = { _ in }
        var setUp: () -> Void = {}
        var notNow: () -> Void = {}
        var openPacer: () -> Void = {}
    }

    let screen: SetupScreen
    /// False for the moment in which nobody knows yet how things are.
    var isReady = true
    var changes: SetupChanges?
    var actions = Actions()

    @State private var showsChanges = false
    @State private var showsPrivacy = false

    private static let size = CGSize(width: 500, height: 519)

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            heading.padding(.bottom, 18)
            rows
            if screen.stage == .choosing { privacy.padding(.top, 14).padding(.horizontal, 4) }
            if let note = screen.note { self.note(note).padding(.top, 14).padding(.horizontal, 4) }
            Spacer(minLength: 12)
            foot.frame(minHeight: 30)
        }
        .padding(.horizontal, 22)
        .padding(.top, 10)
        .padding(.bottom, 20)
        .frame(width: Self.size.width, height: Self.size.height)
        // Up to the window's edge, under its title bar.
        .background(Self.surface)
    }

    /// Darker than the card on it. From macOS 26 on a window's own color is the card's, and what
    /// macOS has for behind a page is nearly white on 27 and a middle grey on 26.
    static var surface: Color {
        let window = Color(nsColor: .windowBackgroundColor)
        if #available(macOS 26, *) { return window.mix(with: .primary, by: 0.04, in: .device) }
        return window
    }

    private var heading: some View {
        HStack(spacing: 14) {
            Image("PacerLogo")
                .resizable()
                .interpolation(.high)
                .frame(width: 46, height: 46)
                .padding(5)
            VStack(alignment: .leading, spacing: 3) {
                Text(screen.title).font(.system(size: 21, weight: .bold))
                Text(screen.subtitle).font(.system(size: 13)).foregroundStyle(.secondary)
            }
        }
    }

    // MARK: - The rows

    private var rows: some View {
        VStack(spacing: 0) {
            ForEach(screen.rows) { row in
                if row.part != screen.rows.first?.part { Divider().padding(.horizontal, 14) }
                self.row(row)
            }
        }
        .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 10, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
        }
    }

    private func row(_ row: SetupScreen.Row) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 3) {
                Text(row.title).font(.system(size: 13.5, weight: .semibold))
                HStack(spacing: 4) {
                    Text(row.detail)
                        .foregroundStyle(row.needsYou ? AnyShapeStyle(Color.needsYou) : AnyShapeStyle(.secondary))
                        .lineLimit(2)
                    if row.hasChanges {
                        Button("Show what changes") { showsChanges = true }
                            .buttonStyle(.plain)
                            .foregroundStyle(Color.accentColor)
                            .popover(isPresented: $showsChanges, arrowEdge: .bottom) { changesPopover }
                    }
                }
                .font(.system(size: 12))
            }
            Spacer(minLength: 0)
            mark(row)
        }
        .padding(.horizontal, 14)
        .frame(height: 62)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private func mark(_ row: SetupScreen.Row) -> some View {
        switch row.mark {
        case .switch(let on, let canChange):
            Toggle(row.title, isOn: Binding(get: { on }, set: { actions.choose(row.part, $0) }))
                .toggleStyle(.switch)
                .labelsHidden()
                .disabled(!canChange || !isReady)
        case .done:
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 18))
                .foregroundStyle(.white, .green)
                .frame(width: 38)
                .accessibilityLabel("Done")
        case .working:
            Spinner().frame(width: 38).accessibilityLabel("Working")
        case .next:
            Circle().strokeBorder(Color.primary.opacity(0.14), lineWidth: 2).frame(width: 18, height: 18).frame(width: 38)
                .accessibilityHidden(true)
        case .button(let button):
            Button(button.title) {
                if button == .showChanges { showsChanges = true } else { actions.press(button) }
            }
            .controlSize(.large)
            .popover(isPresented: button == .showChanges ? $showsChanges : .constant(false), arrowEdge: .bottom) {
                changesPopover
            }
        }
    }

    @ViewBuilder
    private var changesPopover: some View {
        if let changes { SetupChangesView(changes: changes) }
    }

    // MARK: - Below them

    private func note(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 11.5))
            .foregroundStyle(.secondary)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var privacy: some View {
        HStack(alignment: .lastTextBaseline, spacing: 4) {
            Text("Pacer also sends crash reports and how it is used: never prompts, files, projects or accounts. \(Self.changeLink)")
                .foregroundStyle(.secondary)
                .tint(.accentColor)
                .environment(\.openURL, OpenURLAction { _ in
                    showsPrivacy = true
                    return .handled
                })
        }
        .font(.system(size: 11.5))
        .fixedSize(horizontal: false, vertical: true)
        .popover(isPresented: $showsPrivacy, arrowEdge: .bottom) {
            PrivacySwitches().padding(16).frame(width: 380)
        }
    }

    /// In the line, where a button could not be.
    private static let changeLink: AttributedString = {
        var text = AttributedString("Change")
        text.link = URL(string: "pacer-setup:privacy")
        return text
    }()

    @ViewBuilder
    private var foot: some View {
        HStack(spacing: 10) {
            if let progress = screen.progress { HistoryProgressLine(progress: progress) }
            Spacer(minLength: 0)
            switch screen.stage {
            case .choosing:
                // Escape closes what is open above the window, and not the window with it.
                Button("Not Now", action: actions.notNow)
                    .keyboardShortcut(showsChanges || showsPrivacy ? nil : .cancelAction)
                Button("Set Up", action: actions.setUp).keyboardShortcut(.defaultAction).disabled(!isReady)
            case .working:
                Button("Open Pacer") {}.keyboardShortcut(.defaultAction).disabled(true)
            case .done:
                Button("Open Pacer", action: actions.openPacer).keyboardShortcut(.defaultAction)
            }
        }
        .controlSize(.large)
    }
}

/// How far Pacer is with what it reads in.
struct HistoryProgressLine: View {
    let progress: HistoryProgress

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Text(progress.text).font(.system(size: 12)).foregroundStyle(.secondary).lineLimit(1)
            ProgressView(value: progress.share).progressViewStyle(.linear).controlSize(.small)
        }
        .frame(width: 230, alignment: .leading)
    }
}

extension Color {
    /// For a line that asks something of the person: orange, dark enough on white to be read.
    static let needsYou = Color(nsColor: NSColor(name: nil) { appearance in
        appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            ? .systemOrange : NSColor(srgbRed: 0.76, green: 0.35, blue: 0, alpha: 1)
    })
}

/// A part of a ring that goes round, at the size of the check that takes its place.
private struct Spinner: View {
    @State private var turns = false

    var body: some View {
        ZStack {
            Circle().stroke(Color.primary.opacity(0.14), lineWidth: 2)
            Circle()
                .trim(from: 0, to: 0.25)
                .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(turns ? 270 : -90))
        }
        .frame(width: 16, height: 16)
        .onAppear { withAnimation(.linear(duration: 0.9).repeatForever(autoreverses: false)) { turns = true } }
    }
}

/// What is written where, before it is.
struct SetupChangesView: View {
    let changes: SetupChanges

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(changes.parts) { part in
                VStack(alignment: .leading, spacing: 4) {
                    Text(part.title).font(.system(size: 12, weight: .semibold))
                    if !part.lines.isEmpty {
                        Text(part.lines.joined(separator: "\n"))
                            .font(.system(size: 11, design: .monospaced))
                            .textSelection(.enabled)
                            .padding(8)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color.primary.opacity(0.05), in: .rect(cornerRadius: 6))
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(16)
        .frame(width: 420, alignment: .leading)
    }
}
