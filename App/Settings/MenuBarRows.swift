import PacerCore
import PacerUI
import SwiftUI

struct ChipRowInfo {
    let symbol: String
    let title: String
    let subtitle: String
    /// True for a configured scoped chip whose window isn't currently reported
    /// — the row dims and its subtitle reads "paused".
    let isDormant: Bool
}

/// One row in the enabled-chip list. Shows the chip's icon glyph,
/// label, blurb, and up/down/remove controls. Hover reveals the
/// reorder buttons; they stay visible-but-dim otherwise so first-time
/// users discover them without hovering.
struct EnabledChipRow: View {
    let info: ChipRowInfo
    let onRemove: () -> Void
    /// `nil` when this is the first row — disables the "up" arrow.
    let onMoveUp: (() -> Void)?
    /// `nil` when this is the last row — disables the "down" arrow.
    let onMoveDown: (() -> Void)?

    @State private var hovering: Bool = false

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: info.symbol)
                .frame(width: 18)
                .foregroundStyle(info.isDormant ? HierarchicalShapeStyle.tertiary : HierarchicalShapeStyle.secondary)
            VStack(alignment: .leading, spacing: 1) {
                Text(info.title)
                    .font(.callout)
                    .foregroundStyle(info.isDormant ? HierarchicalShapeStyle.secondary : HierarchicalShapeStyle.primary)
                Text(info.subtitle)
                    .font(.caption)
                    .foregroundStyle(info.isDormant ? Color.orange : Color.secondary)
            }
            Spacer()
            HStack(spacing: 4) {
                arrowButton(systemImage: "chevron.up", action: onMoveUp)
                arrowButton(systemImage: "chevron.down", action: onMoveDown)
            }
            .opacity(hovering ? 1.0 : 0.55)
            Button(role: .destructive, action: onRemove) {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove from menu bar")
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }

    @ViewBuilder
    private func arrowButton(
        systemImage: String,
        action: (() -> Void)?
    ) -> some View {
        Button {
            action?()
        } label: {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .buttonStyle(.borderless)
        .disabled(action == nil)
    }
}

/// "Add this chip" row shown below the enabled list. Single-tap to
/// append to the end of the order; the user can then drag it into
/// place with the arrow buttons.
struct AddChipRow: View {
    let info: ChipRowInfo
    let onAdd: () -> Void
    @State private var hovering: Bool = false

    var body: some View {
        Button(action: onAdd) {
            HStack(spacing: 10) {
                Image(systemName: info.symbol)
                    .frame(width: 18)
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(info.title)
                        .font(.callout)
                    Text(info.subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Image(systemName: "plus.circle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.tint)
            }
            .padding(.vertical, 4)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// One selected activity-ring window. Shows the ring's position (1 = outer),
/// its window label + live %, an "unavailable" flag if the window has vanished,
/// and up/down/remove controls. The remove button is nil for the last ring (the
/// icon must always draw at least one).
struct RingWindowRow: View {
    let label: String
    let ringIndex: Int
    let isUnavailable: Bool
    let onRemove: (() -> Void)?
    let onMoveUp: (() -> Void)?
    let onMoveDown: (() -> Void)?

    @State private var hovering: Bool = false

    var body: some View {
        HStack(spacing: 10) {
            // A concentric-rings glyph anchors the row; the number reads out
            // this ring's outer→inner position.
            Image(systemName: "circle.circle")
                .frame(width: 18)
                .foregroundStyle(.secondary)
            Text("Ring \(ringIndex)")
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 44, alignment: .leading)
            Text(label)
                .font(.callout)
                .lineLimit(1)
            if isUnavailable {
                Text("unavailable")
                    .font(.caption2)
                    .foregroundStyle(.orange)
            }
            Spacer()
            HStack(spacing: 4) {
                arrowButton(systemImage: "chevron.up", action: onMoveUp)
                arrowButton(systemImage: "chevron.down", action: onMoveDown)
            }
            .opacity(hovering ? 1.0 : 0.55)
            Button(role: .destructive) { onRemove?() } label: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .disabled(onRemove == nil)
            .help(onRemove == nil ? "At least one ring is required" : "Remove ring")
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }

    @ViewBuilder
    private func arrowButton(systemImage: String, action: (() -> Void)?) -> some View {
        Button { action?() } label: {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .buttonStyle(.borderless)
        .disabled(action == nil)
    }
}

/// "Add this window as a ring" row shown below the selected rings while under
/// the 3-ring cap. Single-tap appends it as the innermost ring.
struct AddRingRow: View {
    let label: String
    let onAdd: () -> Void
    @State private var hovering: Bool = false

    var body: some View {
        Button(action: onAdd) {
            HStack(spacing: 10) {
                Image(systemName: "circle.circle")
                    .frame(width: 18)
                    .foregroundStyle(.secondary)
                Text(label)
                    .font(.callout)
                    .lineLimit(1)
                Spacer()
                Image(systemName: "plus.circle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.tint)
            }
            .padding(.vertical, 4)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

extension PacerSettings.MenuBarChip {
    /// SF Symbol shown in Settings to give each chip-row a visual
    /// anchor. The same icons appear in the menu bar chip-list dropdown
    /// later if we add one — keep them representative.
    var symbolName: String {
        switch self {
        case .icon:          return "gauge.with.dots.needle.50percent"
        case .fiveHourPct:   return "clock"
        case .sevenDayPct:   return "calendar"
        case .todayCost:     return "dollarsign.circle"
        case .todayTokens:   return "number.square"
        case .activeModel:   return "cpu"
        }
    }
}
