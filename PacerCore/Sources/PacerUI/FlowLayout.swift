import SwiftUI

/// Chips in a row that ends at the right, and goes on in a second one where they have no room. Each
/// keeps its own width, so none is cut or wraps within its words.
///
/// It says where its first text stands, so that it lines up with a title beside it.
public struct FlowLayout: Layout {
    private let spacing: CGFloat
    private let rowSpacing: CGFloat

    public init(spacing: CGFloat = 8, rowSpacing: CGFloat = 6) {
        self.spacing = spacing
        self.rowSpacing = rowSpacing
    }

    private struct Row {
        var indices: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func rows(_ subviews: Subviews, within width: CGFloat) -> [Row] {
        var rows: [Row] = []
        for index in subviews.indices {
            let size = subviews[index].sizeThatFits(.unspecified)
            // One that shows nothing, as before its answer, takes no gap either.
            guard size.width > 0 else { continue }
            if let last = rows.last, last.width + spacing + size.width <= width {
                rows[rows.count - 1].width += spacing + size.width
            } else {
                rows.append(Row(width: size.width))
            }
            rows[rows.count - 1].height = max(rows[rows.count - 1].height, size.height)
            rows[rows.count - 1].indices.append(index)
        }
        return rows
    }

    public func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(subviews, within: proposal.width ?? .infinity)
        let gaps = rowSpacing * CGFloat(max(0, rows.count - 1))
        return CGSize(width: rows.map(\.width).max() ?? 0, height: rows.map(\.height).reduce(gaps, +))
    }

    public func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(subviews, within: bounds.width) {
            var x = bounds.maxX - row.width
            for index in row.indices {
                let size = subviews[index].sizeThatFits(.unspecified)
                subviews[index].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2), proposal: .init(size))
                x += size.width + spacing
            }
            y += row.height + rowSpacing
        }
    }

    public func explicitAlignment(
        of guide: VerticalAlignment, in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) -> CGFloat? {
        guard guide == .firstTextBaseline, let row = rows(subviews, within: bounds.width).first,
              let first = row.indices.first else { return nil }
        let size = subviews[first].sizeThatFits(.unspecified)
        let baseline = subviews[first].dimensions(in: .init(size))[explicit: .firstTextBaseline]
        return baseline.map { bounds.minY + (row.height - size.height) / 2 + $0 }
    }
}
