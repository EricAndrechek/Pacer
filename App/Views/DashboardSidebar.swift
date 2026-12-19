import PacerCore
import PacerUI
import SwiftUI

/// The window's left pane: brand, destinations, the footer, Settings.
///
/// Its own view (it was a property of `ContentView`) so a diagnostic render
/// can draw it without the split view around it (`LiveRenderMode`'s
/// `sidebar` page).
///
/// Custom-rendered list (rather than the default `List`/`Section` pair) so we
/// can place the app brand at top and pin Settings to the bottom — both common
/// macOS sidebar idioms that `List` makes awkward.
struct DashboardSidebar: View {
    typealias Destination = ContentView.Destination

    let selection: Binding<Destination>

    /// Widest sidebar tab label at the *current* Dynamic Type size,
    /// measured off-screen by `sidebarLabelProbe`. `nil` until the first
    /// measurement lands — `sidebarMinWidth` errs wide until then so a
    /// label can never clip in the gap. Grows with accessibility text.
    @State private var measuredLabelWidth: CGFloat?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            sidebarBrand
                .padding(.horizontal, 12)
                .padding(.top, 16)
                .padding(.bottom, 12)

            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    SidebarSection(title: "Overview") {
                        SidebarItem(
                            destination: .dashboard,
                            selection: selection
                        )
                    }

                    SidebarSection(title: "Activity") {
                        SidebarItem(destination: .history, selection: selection)
                        SidebarItem(destination: .projects, selection: selection)
                        SidebarItem(destination: .models, selection: selection)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
            }

            Spacer(minLength: 0)

            // The foot: an update once one is ready, then Feedback and
            // Settings as rows like the ones above, then which Pacer this is.
            SidebarFooter(status: UpdateStatus.shared, selection: selection)
        }
        // `.navigationSplitViewColumnWidth(min:ideal:max:)` is the
        // single source of truth for sidebar width — the redundant
        // `.frame(...)` we used to set on the same VStack confused
        // the resize handle and let the user drag the divider past
        // the intended bounds. Drop the .frame so SwiftUI clamps
        // resize gestures to these limits cleanly.
        //
        // The MIN is derived, not hardcoded. The selection pill already
        // spans the full column width (SidebarItem ends in a trailing
        // Spacer), so the only thing the minimum has to protect is the
        // label not clipping. `sidebarLabelProbe` measures the widest
        // tab label at the current Dynamic Type size + semibold weight
        // (the worst case), and `sidebarMinWidth` adds the fixed chrome
        // around it. That way the floor is exactly "comfortably above
        // the width the text needs" and grows automatically with the
        // user's accessibility text size — no magic 220 that's too wide
        // at the default size and could still clip at larger ones.
        .overlay(alignment: .topLeading) { sidebarLabelProbe }
        .navigationSplitViewColumnWidth(
            min: sidebarMinWidth,
            ideal: max(230, sidebarMinWidth),
            max: max(290, sidebarMinWidth + 60)
        )
        // Keep the standard sidebar toggle (View → Show / Hide
        // Sidebar, plus the toolbar button). Previously removed for
        // visual cleanliness — but combined with the resize divider,
        // the user could drag-collapse the sidebar with no clear way
        // to bring it back. The toggle is the recovery path.
        // Make the sidebar a focus target so up/down arrows cycle
        // through destinations, matching macOS-native sidebar nav.
        // .focusEffectDisabled keeps the system focus ring off the
        // big VStack — individual SidebarItem rows surface selection
        // with their own background tint.
        .focusable()
        .focusEffectDisabled()
        .onKeyPress(.upArrow) {
            moveSelection(by: -1)
            return .handled
        }
        .onKeyPress(.downArrow) {
            moveSelection(by: 1)
            return .handled
        }
    }

    /// Cycle the sidebar selection by `delta` positions, wrapping at
    /// the ends. Only the navigation destinations participate — we
    /// skip Settings on cycle so up/down doesn't bounce out of the
    /// usage views into Settings every time you reach the bottom of
    /// "Activity."
    private func moveSelection(by delta: Int) {
        let order: [Destination] = [.dashboard, .history, .projects, .models, .settings]
        let current = selection.wrappedValue
        guard let idx = order.firstIndex(of: current) else {
            selection.wrappedValue = .dashboard
            return
        }
        let next = (idx + delta + order.count) % order.count
        selection.wrappedValue = order[next]
    }

    /// The sidebar's minimum drag width. Not a magic number: it's the
    /// fixed chrome that wraps a tab label plus the measured width of
    /// the widest label at the current text size, plus a small comfort
    /// gap so the label never sits flush against the clip point.
    ///
    /// Chrome accounting, per row, leading→trailing:
    ///   8  ScrollView content VStack `.padding(.horizontal, 8)`
    /// + 10 SidebarItem button `.padding(.horizontal, 10)`
    /// + 18 icon frame width
    /// + 10 icon↔label HStack spacing
    /// + 10 trailing button padding
    /// + 8  trailing VStack padding
    /// = 64, plus ~18 the split view reserves for the column inset and
    /// resize divider ⇒ 82pt of size-independent structure.
    private var sidebarMinWidth: CGFloat {
        let chrome: CGFloat = 82
        let comfort: CGFloat = 14
        // Until the probe reports a real (positive) width, err WIDE — a
        // safe over-estimate that can't clip a label — rather than
        // guessing narrow. Once measured, the measured width governs
        // exactly; there's deliberately no `max()` flooring that would
        // let a stale guess override a correct, smaller measurement.
        guard let measured = measuredLabelWidth, measured > 0 else { return 210 }
        return chrome + comfort + measured
    }

    /// Off-screen probe that measures the widest tab label at the
    /// current Dynamic Type size and the *selected* (semibold) weight —
    /// the worst case for truncation. Its intrinsic width flows out
    /// through `SidebarLabelWidthKey` and feeds `sidebarMinWidth`, so the
    /// resize floor can never be dragged narrow enough to clip a label
    /// at any accessibility text size, and never wider than it needs to
    /// be at the default size. Hidden and non-interactive so it only
    /// contributes geometry, never pixels or hit-testing.
    private var sidebarLabelProbe: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Destination.allCases) { dest in
                Text(dest.title)
                    .font(.body)
                    .fontWeight(.semibold)
                    .fixedSize()
            }
            // The Feedback row is never selected, so it is measured regular.
            Text(FeedbackCopy.button)
                .font(.body)
                .fixedSize()
        }
        // `.fixedSize()` makes each row take its intrinsic width, so the
        // VStack's width is exactly the widest label — independent of the
        // column width, which is what keeps this from becoming a layout
        // feedback loop. `onGeometryChange` (macOS 15+) reads that width
        // directly, no PreferenceKey / GeometryReader-in-background dance.
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { measuredLabelWidth = $0 }
        .hidden()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    /// Top-of-sidebar brand block: app glyph + name. Freshness moved
    /// to the toolbar (matches macOS-native pattern). Sidebar header
    /// now reads as a clean brand mark with no inline status.
    private var sidebarBrand: some View {
        HStack(spacing: 10) {
            Image("PacerLogo")
                .resizable()
                .interpolation(.high)
                .frame(width: 26, height: 26)
            // `.title3` ≈ prior 15pt; Dynamic-Type-aware so the brand
            // mark scales with Display & Text Size.
            Text("Pacer")
                .font(.title3)
                .fontWeight(.semibold)
            Spacer(minLength: 0)
        }
    }
}

/// The sidebar's foot, top to bottom: the update row while an update is ready
/// (`PacerUpdateAction`), a divider, Feedback and Settings as sidebar rows,
/// and the version line, which says "Downloading 0.9.5…" while one downloads.
///
/// Feedback is a row like the destinations, not a control parked above the
/// divider: it looks like part of the app, and it is as easy to hit as they
/// are.
///
/// Reads `status.state` in its own body, so it follows the check and the
/// install hold whatever else redraws.
private struct SidebarFooter: View {
    let status: UpdateStatus
    let selection: Binding<ContentView.Destination>

    var body: some View {
        let state = status.state
        VStack(alignment: .leading, spacing: 0) {
            // Padded only while it draws something: padding around nothing
            // is still ten points of gap.
            if state.readyVersion != nil {
                PacerUpdateAction(state: state) { status.installNow() }
                    .padding(.horizontal, 8)
                    .padding(.bottom, 10)
            }

            Divider().opacity(0.4)
            VStack(alignment: .leading, spacing: 2) {
                SidebarRow(title: FeedbackCopy.button, systemImage: "bubble.left.and.text.bubble.right",
                           isSelected: false) {
                    FeedbackWindow.shared.show(from: .sidebar)
                }
                .help(FeedbackCopy.subheading)
                SidebarItem(destination: .settings, selection: selection)
            }
            .padding(.horizontal, 8)
            .padding(.top, 8)

            // Under the rows' icons (8 + 10).
            PacerVersionLabel(status.version, state: state)
                .padding(.leading, 18)
                .padding(.trailing, 12)
                .padding(.top, 6)
                .padding(.bottom, 10)
        }
    }
}

// MARK: - Sidebar building blocks

private struct SidebarSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title.uppercased())
                .font(.system(size: 10, weight: .semibold))
                .tracking(0.6)
                .foregroundStyle(.secondary)
                .padding(.leading, 10)
                .padding(.bottom, 2)
            content()
        }
    }
}

private struct SidebarItem: View {
    let destination: ContentView.Destination
    @Binding var selection: ContentView.Destination

    private var isSelected: Bool { selection == destination }

    var body: some View {
        SidebarRow(title: destination.title, systemImage: destination.systemImage(selected: isSelected),
                   isSelected: isSelected) {
            selection = destination
        }
    }
}

/// One sidebar row: a destination (`SidebarItem`) or an action (Feedback).
private struct SidebarRow: View {
    let title: String
    let systemImage: String
    let isSelected: Bool
    let action: () -> Void
    @State private var hovering: Bool = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: systemImage)
                    .font(.body.weight(.medium))
                    .frame(width: 18, alignment: .center)
                    .foregroundStyle(isSelected ? Color.white : Color.primary)
                Text(title)
                    .font(.body)
                    .fontWeight(isSelected ? .semibold : .regular)
                    .foregroundStyle(isSelected ? Color.white : Color.primary)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(background)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }

    private var background: Color {
        if isSelected {
            return Color.accentColor
        }
        if hovering {
            return Color.primary.opacity(0.06)
        }
        return Color.clear
    }
}
