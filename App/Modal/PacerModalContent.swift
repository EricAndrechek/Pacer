import PacerUI
import SwiftUI

/// Standard wrapper every modal-presented detail view uses. Pins a
/// thin toolbar at the top (back chevron + title block + trailing
/// actions + close button) and renders the supplied content in a
/// ScrollView below. The toolbar reads its back / dismiss actions
/// from the environment so the same chrome is reused by every
/// destination without per-view plumbing.
///
/// **Why a wrapper instead of letting each detail view roll its own
/// header HStack:** the previous pattern put the back button, the
/// page title, "Reveal in Finder", and the Close button on the same
/// HStack, sandwiching the title between four control affordances.
/// The title fought the controls for space and the bordered "Back"
/// button looked like a body button rather than chrome. Lifting the
/// chrome into one component lets every modal share a single layout
/// (and one place to fix sizing / styling regressions).
struct PacerModalContent<Trailing: View, Content: View>: View {
    let title: String
    let subtitle: String?
    let minWidth: CGFloat
    let idealWidth: CGFloat
    let minHeight: CGFloat
    let idealHeight: CGFloat
    let trailing: () -> Trailing
    let content: () -> Content

    @Environment(\.pacerModalBack) private var back
    @Environment(\.dismissModal) private var dismiss

    init(
        title: String,
        subtitle: String? = nil,
        minWidth: CGFloat = 540,
        idealWidth: CGFloat = 620,
        minHeight: CGFloat = 460,
        idealHeight: CGFloat = 560,
        @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() },
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.subtitle = subtitle
        self.minWidth = minWidth
        self.idealWidth = idealWidth
        self.minHeight = minHeight
        self.idealHeight = idealHeight
        self.trailing = trailing
        self.content = content
    }

    var body: some View {
        VStack(spacing: 0) {
            chrome
            // ScrollView lives below the chrome so the toolbar stays
            // pinned while content scrolls. `scrollIndicators(.never)`
            // matches every other modal-resident scroll in the app.
            ScrollView {
                VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
                    content()
                }
                .padding(24)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollIndicators(.never)
        }
        .frame(
            minWidth: minWidth, idealWidth: idealWidth,
            minHeight: minHeight, idealHeight: idealHeight
        )
    }

    private var chrome: some View {
        HStack(spacing: 10) {
            // Back chevron only when there's a parent to return to.
            // Plain icon-button style + secondary tint mimics native
            // toolbar back affordances (Safari, Mail, Finder column
            // view) rather than a bordered body button. The
            // Color.clear placeholder forces the slot to reserve
            // width even when the button isn't rendered, so the
            // title's left edge doesn't shift between root and
            // pushed views.
            ZStack(alignment: .leading) {
                Color.clear
                    .frame(width: 28, height: 22)
                if let back {
                    PacerModalIconButton(
                        systemName: "chevron.backward",
                        help: "Back  ⌘[",
                        accessibilityLabel: "Back",
                        size: 13,
                        action: { back() }
                    )
                }
            }

            VStack(alignment: .leading, spacing: 0) {
                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .fontDesign(.rounded)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            Spacer(minLength: 12)

            HStack(spacing: 4) {
                trailing()
            }

            PacerModalIconButton(
                systemName: "xmark",
                help: "Close  Esc",
                accessibilityLabel: "Close",
                size: 11,
                circled: true,
                action: { dismiss() }
            )
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(minHeight: 38)
        .background(.bar)
        .overlay(alignment: .bottom) {
            Divider()
        }
    }
}

/// Icon-only chrome button used for back / close / Reveal in Finder /
/// transcript open. Plain style (no rectangular fill) so the chrome
/// reads as toolbar rather than body content. Hover lights a soft
/// circular background — matches the visual idiom of native macOS
/// toolbar buttons and toolbar-style controls in Sequoia inspectors.
struct PacerModalIconButton: View {
    let systemName: String
    let help: String
    let accessibilityLabel: String
    let size: CGFloat
    let circled: Bool
    let action: () -> Void
    @State private var hovering = false

    init(
        systemName: String,
        help: String,
        accessibilityLabel: String,
        size: CGFloat = 12,
        circled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.systemName = systemName
        self.help = help
        self.accessibilityLabel = accessibilityLabel
        self.size = size
        self.circled = circled
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: size, weight: .semibold))
                .frame(width: 22, height: 22)
                .background(background)
                .foregroundStyle(hovering ? Color.primary : Color.secondary)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(help)
        .accessibilityLabel(Text(accessibilityLabel))
    }

    @ViewBuilder
    private var background: some View {
        if circled {
            Circle()
                .fill(Color.primary.opacity(hovering ? 0.12 : 0.06))
        } else {
            RoundedRectangle(cornerRadius: 5, style: .continuous)
                .fill(Color.primary.opacity(hovering ? 0.10 : 0))
        }
    }
}
