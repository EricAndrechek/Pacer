import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Over the Projects tab while it shows one collection: its name and what it comes to.
struct CollectionHeader: View {
    let collection: ProjectsTab.Collection
    let onEdit: () -> Void
    let onClear: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Circle().fill(collection.color).frame(width: 10, height: 10)
            Text(collection.name).font(.system(size: 15, weight: .semibold))
            Text("\(collection.used) project\(collection.used == 1 ? "" : "s") · \(pacerCost(collection.costUSD)) · \(pacerTokens(collection.tokens))")
                .font(.caption).foregroundStyle(.secondary)
            PacerPricePendingMark(models: collection.pricePendingModels)
            Spacer()
            Button("Edit collection", action: onEdit)
                .pacerDenseControl()
            Button(action: onClear) {
                Label("All projects", systemImage: "xmark.circle.fill")
            }
            .pacerDenseControl().buttonStyle(.borderless)
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(collection.color.opacity(0.08)))
    }
}

/// What a collection costs by the collections inside it.
struct CollectionPartsCard: View {
    let collection: ProjectsTab.Collection

    var body: some View {
        let largest = collection.parts.map(\.share).max() ?? 1
        PacerCard("Made up of") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(collection.parts) { part in
                    row(part, of: largest)
                }
            }
        } footer: {
            if collection.partsOverlap {
                Text("Sub-collections share some projects, so their percentages add up to more than 100%.")
            }
        }
    }

    private func row(_ part: ProjectsTab.Part, of largest: Double) -> some View {
        let hue = part.color ?? .secondary
        return VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 8) {
                Circle().fill(hue).frame(width: 8, height: 8)
                Text(part.name)
                    .font(.callout)
                    .foregroundStyle(part.color == nil ? .secondary : .primary)
                Spacer(minLength: 8)
                Text("\(SafeInt.value(part.share * 100, rounding: .toNearestOrAwayFromZero))%")
                    .font(.system(size: 12, weight: .semibold)).monospacedDigit()
                Text(pacerCost(part.costUSD))
                    .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    .frame(width: 64, alignment: .trailing)
            }
            GeometryReader { space in
                RoundedRectangle(cornerRadius: 2, style: .continuous)
                    .fill(hue.opacity(0.55))
                    .frame(width: largest > 0 ? space.size.width * (part.share / largest) : 0, height: 5)
            }
            .frame(height: 5)
        }
    }
}
