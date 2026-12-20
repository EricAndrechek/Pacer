import PacerFeed
import PacerUI
import SwiftUI

/// The weeks of a `HeatmapCard`, with the bubble over the day under the pointer.
struct HeatmapGrid: View {
    let year: Heatmap
    let metric: Heatmap.Metric
    let scale: Heatmap.Scale
    let openDay: (String) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Given from outside only by a render, which has no pointer.
    @State var hovered: String?
    @State private var hoveredFrame: CGRect?
    @State private var enter: Task<Void, Never>?
    @State private var leave: Task<Void, Never>?

    fileprivate static let space = "heatmap"
    /// GitHub's sizes. The names of the weekdays have room for "Wed".
    fileprivate static let cell: CGFloat = 11
    private static let gap: CGFloat = 2
    private static let weekdays: CGFloat = 28
    /// From a cell's top to the middle of the bubble, which is about 40 pt high.
    private static let bubbleOffset: CGFloat = 30
    /// So long over a first cell, so that a pointer on its way across shows nothing. From one cell
    /// to the next there is no wait, and none between them in which the bubble would go.
    private static let dwell: Duration = .milliseconds(180)
    private static let grace: Duration = .milliseconds(60)

    var body: some View {
        let hovered = self.hovered
        ZStack(alignment: .topLeading) {
            ScrollView(.horizontal, showsIndicators: false) {
                VStack(alignment: .leading, spacing: 4) {
                    monthNames
                    HStack(alignment: .top, spacing: Self.gap) {
                        weekdayNames
                        ForEach(Array(year.weeks.enumerated()), id: \.offset) { _, days in
                            HeatmapWeek(
                                days: days, metric: metric, scale: scale,
                                hovered: days.contains { $0?.id == hovered } ? hovered : nil,
                                openDay: openDay, hover: hover
                            )
                            .equatable()
                        }
                    }
                }
                .padding(.vertical, 6)
            }
            // Beside the scroll view and not in it, which would cut it off above the grid.
            if let day = day(hovered), let frame = hoveredFrame {
                HeatmapBubble(color: Heatmap.color(scale.level(of: day.value(metric))),
                              value: metric.text(day.value(metric)),
                              metric: metric.label.lowercased(), day: day.name)
                    .fixedSize()
                    .position(x: frame.midX, y: frame.minY - Self.bubbleOffset)
                    .allowsHitTesting(false)
                    .transition(.opacity)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovered)
                    .zIndex(10)
            }
        }
        .coordinateSpace(name: Self.space)
        .onPreferenceChange(HeatmapHoveredFrame.self) { hoveredFrame = $0 }
    }

    private func day(_ id: String?) -> Heatmap.Day? {
        guard let id else { return nil }
        return year.weeks.lazy.joined().first { $0?.id == id } ?? nil
    }

    private func hover(_ id: String, _ isInside: Bool) {
        enter?.cancel()
        leave?.cancel()
        if isInside, hovered != nil {
            hovered = id
        } else if isInside {
            enter = Task {
                try? await Task.sleep(for: Self.dwell)
                if !Task.isCancelled { hovered = id }
            }
        } else {
            leave = Task {
                try? await Task.sleep(for: Self.grace)
                if !Task.isCancelled, hovered == id { hovered = nil }
            }
        }
    }

    private var monthNames: some View {
        HStack(alignment: .center, spacing: Self.gap) {
            Spacer().frame(width: Self.weekdays, height: 12)
            ForEach(Array(year.months.enumerated()), id: \.offset) { _, name in
                Text(name ?? "")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: true, vertical: false)
                    .frame(width: Self.cell, height: 12, alignment: .leading)
            }
        }
    }

    /// Every second one, as GitHub has them.
    private var weekdayNames: some View {
        VStack(alignment: .trailing, spacing: Self.gap) {
            ForEach(0..<7, id: \.self) { row in
                Text([0: "Mon", 2: "Wed", 4: "Fri"][row] ?? "")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .frame(width: Self.weekdays, height: Self.cell, alignment: .trailing)
            }
        }
        .padding(.trailing, 6)
    }
}

/// Its seven days. Equal by what is drawn, so that the pointer over one week draws that one.
private struct HeatmapWeek: View, Equatable {
    let days: [Heatmap.Day?]
    let metric: Heatmap.Metric
    let scale: Heatmap.Scale
    /// The day under the pointer, when it is in this week.
    let hovered: String?
    let openDay: (String) -> Void
    let hover: (String, Bool) -> Void

    nonisolated static func == (one: Self, other: Self) -> Bool {
        one.days == other.days && one.metric == other.metric && one.scale == other.scale
            && one.hovered == other.hovered
    }

    var body: some View {
        VStack(spacing: 2) {
            ForEach(0..<7, id: \.self) { weekday in
                if let day = days[weekday] {
                    cell(day)
                } else {
                    Color.clear.frame(width: HeatmapGrid.cell, height: HeatmapGrid.cell)
                }
            }
        }
    }

    @ViewBuilder
    private func cell(_ day: Heatmap.Day) -> some View {
        let value = day.value(metric), level = scale.level(of: value)
        let square = RoundedRectangle(cornerRadius: 2)
        if level == 0 {
            // Nothing to open, so nothing happens under the pointer either.
            square.fill(Heatmap.color(0)).frame(width: HeatmapGrid.cell, height: HeatmapGrid.cell)
        } else {
            let isHovered = day.id == hovered
            Button { openDay(day.id) } label: {
                square.fill(Heatmap.color(level))
                    .overlay { if isHovered { square.stroke(Color.primary.opacity(0.55), lineWidth: 1) } }
                    .frame(width: HeatmapGrid.cell, height: HeatmapGrid.cell)
                    .contentShape(Rectangle())
                    .background { if isHovered { frameReader } }
            }
            .buttonStyle(.plain)
            .onHover { hover(day.id, $0) }
            .accessibilityLabel("\(day.name): \(spoken(value))")
            .accessibilityHint("Opens the day's detailed breakdown")
        }
    }

    /// Where the bubble goes, also when the grid is scrolled meanwhile.
    private var frameReader: some View {
        GeometryReader { geometry in
            Color.clear.preference(key: HeatmapHoveredFrame.self, value: geometry.frame(in: .named(HeatmapGrid.space)))
        }
    }

    private func spoken(_ value: Double) -> String {
        metric == .sessions ? "\(Int(value)) session\(value == 1 ? "" : "s")" : metric.exactText(value)
    }
}

/// Only one cell ever says where it is.
private struct HeatmapHoveredFrame: PreferenceKey {
    static let defaultValue: CGRect? = nil
    static func reduce(value: inout CGRect?, nextValue: () -> CGRect?) { value = value ?? nextValue() }
}

/// What a popover looks like, but in our own view, as clicks have to go through it.
private struct HeatmapBubble: View {
    let color: Color
    let value: String
    let metric: String
    let day: String

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: 3)
                        .fill(color)
                        .frame(width: 10, height: 10)
                    Text(value)
                        .font(.system(size: 14, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                    Text(metric)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                }
                Text(day)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                Text("Click to drill in")
                    .font(.system(size: 9))
                    .foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(Color(nsColor: .windowBackgroundColor))
            }
            .overlay {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(PacerDesign.cardStroke, lineWidth: 1)
            }
            Arrow()
                .fill(Color(nsColor: .windowBackgroundColor))
                .frame(width: 10, height: 6)
                .overlay { Arrow().stroke(PacerDesign.cardStroke, lineWidth: 1) }
                // Over the edge of the bubble, or that would go across it.
                .offset(y: -1)
        }
        .compositingGroup()
        .shadow(color: .black.opacity(0.18), radius: 8, x: 0, y: 4)
    }

    private struct Arrow: Shape {
        func path(in rect: CGRect) -> Path {
            var path = Path()
            path.move(to: CGPoint(x: rect.minX, y: rect.minY))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY))
            path.addLine(to: CGPoint(x: rect.midX, y: rect.maxY))
            path.closeSubpath()
            return path
        }
    }
}
