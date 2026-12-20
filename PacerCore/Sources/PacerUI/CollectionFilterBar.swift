import SwiftUI

/// The horizontal collection filter: "All" plus one chip per collection, and
/// New / Manage. Shared by the Projects and History tabs so the same control
/// scopes both (#200): two hand-rolled copies would drift.
///
/// Takes plain values and closures, not `ProjectCollection`, so a caller that
/// holds either a rollup or just a collection row can drive it. `selection` is
/// the active collection id, `""` for All; it is read by the caller in its own
/// `body` and passed in (AGENTS.md, "SwiftUI state and data flow").
public struct PacerCollectionFilterBar: View {
    public struct Chip: Identifiable, Equatable, Sendable {
        public let id: String
        public let name: String
        public let hue: Color
        /// The collection's cost, when the caller has one to show beside the
        /// name; nil draws the name alone.
        public let cost: Double?
        /// The models in that cost that have no price yet (`PacerPricePending`).
        public let pricePendingModels: [String]
        public init(id: String, name: String, hue: Color, cost: Double?, pricePendingModels: [String] = []) {
            self.id = id
            self.name = name
            self.hue = hue
            self.cost = cost
            self.pricePendingModels = pricePendingModels
        }
    }

    private let chips: [Chip]
    private let selection: String
    private let onSelect: (String) -> Void
    private let onNew: () -> Void
    private let onManage: () -> Void

    /// `onSelect` gets the tapped chip's id, or `""` when the active chip is
    /// tapped again (back to All).
    public init(
        chips: [Chip],
        selection: String,
        onSelect: @escaping (String) -> Void,
        onNew: @escaping () -> Void,
        onManage: @escaping () -> Void
    ) {
        self.chips = chips
        self.selection = selection
        self.onSelect = onSelect
        self.onNew = onNew
        self.onManage = onManage
    }

    public var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                if chips.isEmpty {
                    Text("Collections")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                    Button(action: onNew) {
                        Label("Group projects…", systemImage: "plus.circle")
                    }
                    .pacerDenseControl()
                    .buttonStyle(.borderless)
                    .help("Roll up related projects into a collection you can filter by, right here.")
                } else {
                    chip(Chip(id: "", name: "All", hue: .secondary, cost: nil))
                    ForEach(chips, content: chip)
                    Divider().frame(height: 16).padding(.horizontal, 2)
                    Button(action: onNew) { Image(systemName: "plus") }
                        .pacerDenseControl().buttonStyle(.borderless).help("New collection")
                    Button("Manage", action: onManage)
                        .pacerDenseControl().buttonStyle(.borderless)
                }
            }
            .padding(.vertical, 2)
        }
    }

    private func chip(_ chip: Chip) -> some View {
        let (id, hue) = (chip.id, chip.hue)
        let active = selection == id
        return Button {
            onSelect(active ? "" : id)
        } label: {
            HStack(spacing: 5) {
                if !id.isEmpty {
                    Circle().fill(hue).frame(width: 7, height: 7)
                }
                Text(chip.name)
                    .font(.system(size: 12, weight: active ? .semibold : .regular))
                if let cost = chip.cost {
                    Text(pacerCost(cost))
                        .font(.system(size: 11)).monospacedDigit()
                        .foregroundStyle(.secondary)
                    PacerPricePendingMark(models: chip.pricePendingModels)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(active ? hue.opacity(0.20) : Color.primary.opacity(0.06)))
            .overlay(Capsule().stroke(active ? hue.opacity(0.55) : Color.clear, lineWidth: 1))
        }
        .buttonStyle(.plain)
    }
}
