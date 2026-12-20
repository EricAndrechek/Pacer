import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// A column of the pace card: one limit.
///
/// Of one that is not read any more the number stays, as it is the last that anybody knew, and what
/// says something about now goes: when it resets, and how fast it fills.
struct PaceColumn: View {
    let limit: PaceCard.Limit
    /// Nil where it is said elsewhere, or there is only one.
    let owner: PaceCard.Account?
    @State private var hovering = false
    @State private var sharing = false

    private static let chartHeight: CGFloat = 96

    var body: some View {
        // Read here, so that what it presents opens at once (AGENTS.md).
        let _ = sharing
        let now = PacerViewClock.minute.now
        let cycle = limit.cycle(at: now)
        let line = limit.line(at: now)
        VStack(alignment: .leading, spacing: 8) {
            header(cycle, line, now)
            VStack(alignment: .leading, spacing: 0) {
                number(cycle, now)
                age(cycle)
            }
            chips(now)
            chart(cycle, line)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onHover { hovering = $0 }
    }

    // MARK: - The line at the top

    private func header(_ cycle: DisplayCycle?, _ line: PaceChartView.Data?, _ now: Date) -> some View {
        HStack(spacing: 8) {
            if limit.isActive {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Currently the active limit")
                    .help("Currently the active limit for this account")
            }
            Eyebrow(text: limit.name + (owner.map { " · \($0.name)" } ?? ""))
            if owner?.isSignedIn == true { SignedInChip() }
            if let severity = limit.severity {
                Chip(text: severity.word, tint: severity.band.color, size: .compact)
            }
            Spacer(minLength: 8)
            shareButton(cycle, line)
            resetCaption(cycle, now)
        }
    }

    @ViewBuilder
    private func resetCaption(_ cycle: DisplayCycle?, _ now: Date) -> some View {
        Group {
            if limit.isStale {
                EmptyView()
            } else if cycle?.isAwaiting == true {
                Text("cycle reset · awaiting").foregroundStyle(.secondary)
            } else if let resetsAt = limit.resetsAt {
                let whole = pacerResetCaption(resetsAt: resetsAt, durationSeconds: limit.duration, now: now)
                let parts = whole.components(separatedBy: " · ")
                // Always one line: with two the whole page would move as the words get longer.
                ViewThatFits(in: .horizontal) {
                    Text(whole).lineLimit(1)
                    if parts.count > 1 { Text("resets \(parts[parts.count - 1])").lineLimit(1) }
                    Text(whole).lineLimit(1).truncationMode(.tail)
                }
                .foregroundStyle(.secondary)
                .help(whole)
            } else if limit.used != nil {
                Text("idle · no active window").foregroundStyle(.secondary)
            } else {
                Text("resets unknown").foregroundStyle(.tertiary)
            }
        }
        .font(.system(size: 10))
    }

    // MARK: - The number

    @ViewBuilder
    private func number(_ cycle: DisplayCycle?, _ now: Date) -> some View {
        if let used = limit.used, let cycle, !cycle.isAwaiting {
            let even = cycle.paceFraction * 100
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                big(Self.percent(used))
                    .foregroundStyle(PaceBand(usedPct: used, paceEndPct: even).color)
                    .help(limit.readAt.map { "read \(Self.percent(used)) \(PacerReadAge.string($0, now: now))" } ?? "")
                Text("/")
                    .font(.system(size: 16))
                    .foregroundStyle(.tertiary)
                Text(Self.percent(even))
                    .font(.system(size: 16, weight: .medium, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        } else if let used = limit.used, limit.resetsAt == nil {
            // No window runs, so there is no even pace.
            big(Self.percent(used)).foregroundStyle(.secondary)
        } else {
            big("--").foregroundStyle(.tertiary)
        }
    }

    private func big(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 26, weight: .semibold, design: .rounded))
            .monospacedDigit()
    }

    private static func percent(_ value: Double) -> String {
        "\(SafeInt.value(value, rounding: .toNearestOrAwayFromZero))%"
    }

    /// Always as high as a line, as everything below moves with it.
    @ViewBuilder
    private func age(_ cycle: DisplayCycle?) -> some View {
        Group {
            if let readAt = limit.readAt, cycle?.isAwaiting != true {
                PacerReadAge.label("read", readAt, help: staleHelp.map { help in { _ in help } })
                    .foregroundStyle(limit.isStale ? .orange : .secondary)
            } else {
                Text(" ")
            }
        }
        .font(.system(size: 10))
        .lineLimit(1)
    }

    private var staleHelp: String? {
        guard limit.isStale else { return nil }
        return limit.whyStale ?? "Nothing newer was read of this account."
    }

    /// Always as high as a chip, for the same reason.
    private func chips(_ now: Date) -> some View {
        ZStack(alignment: .leading) {
            Chip(text: "·", systemImage: "circle", tint: .clear, size: .compact)
                .hidden()
                .accessibilityHidden(true)
            if let burn = limit.burn(at: now) {
                Chip(text: burn, systemImage: "arrow.up.right", tint: .secondary, size: .compact)
                    .fixedSize()
                    .help("Over the last 30 minutes of readings.")
            }
        }
    }

    // MARK: - The chart

    @ViewBuilder
    private func chart(_ cycle: DisplayCycle?, _ line: PaceChartView.Data?) -> some View {
        if cycle?.isAwaiting == true {
            instead("Awaiting first sample of new cycle", "Pacer will plot the new cycle once a fresh sample arrives.")
        } else if let line {
            PaceChartView(data: line, style: .detailed).frame(height: Self.chartHeight)
        } else if limit.used != nil, limit.resetsAt == nil {
            instead("No usage in this window yet", "The window starts when you next use Claude.")
        } else {
            Text(limit.used == nil ? "no reading yet" : "collecting…")
                .font(.system(size: 11))
                .foregroundStyle(.tertiary)
                .frame(height: Self.chartHeight)
        }
    }

    private func instead(_ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
            Text(detail)
                .font(.system(size: 11))
                .foregroundStyle(.tertiary)
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .frame(height: Self.chartHeight, alignment: .topLeading)
    }

    // MARK: - The chart as a picture

    @ViewBuilder
    private func shareButton(_ cycle: DisplayCycle?, _ line: PaceChartView.Data?) -> some View {
        if let picture = picture(cycle, line) {
            Button { sharing = true } label: {
                Image(systemName: "square.and.arrow.up")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Share this chart as an image")
            .opacity(hovering || sharing ? 1 : 0)
            .onChange(of: hovering) { _, isOver in
                if isOver { ChartShareShownGate.report(kind) }
            }
            .popover(isPresented: $sharing, arrowEdge: .bottom) {
                ChartShareSheet(fileName: picture.fileName, chart: kind) { scheme in
                    AnyView(PaceShareCard(payload: picture, scheme: scheme))
                }
                .onAppear { Analytics.capture(.detailOpened(.chartShare)) }
            }
        }
    }

    private var kind: AnalyticsEvent.ShareChart {
        limit.isScoped ? .scoped : limit.duration <= 6 * 3600 ? .fiveHour : .sevenDay
    }

    private func picture(_ cycle: DisplayCycle?, _ line: PaceChartView.Data?) -> PaceSharePayload? {
        guard let line, let cycle, let used = limit.used, let resetsAt = limit.resetsAt else { return nil }
        // "5-hour" as a title is "5-Hour".
        let name = limit.isScoped ? limit.name : limit.name.capitalized
        let word = limit.name.lowercased().replacingOccurrences(of: " ", with: "-")
            .filter { $0.isLetter || $0.isNumber || $0 == "-" }
        return PaceSharePayload(
            title: "\(name) Usage Pace", data: line, duration: limit.duration, resetsAt: resetsAt, usedPct: used,
            paceEndPct: cycle.paceFraction * 100, fileName: "pacer-\(word.isEmpty ? "window" : word)-pace.png")
    }
}
