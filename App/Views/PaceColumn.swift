import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// A column of the pace card: one limit.
///
/// Of one that is not read any more the number stays, as it is the last that anybody knew, and what
/// says something about now goes: when it resets, and how fast it fills.
///
/// Between two readings the number is the daemon's estimate, with its decimal, and the line under
/// it says what was read: "estimate · Anthropic read 42% 3m ago". Where the next reading will
/// likely be is one step in, on hovering the number.
///
/// Compared (`==`), and drawn again only when what it shows is another: a new reading of one
/// account is a new card, and every other column of it is as it was, chart and all. An estimate
/// that moved, or ends at another time, is another (`PaceCard.Column`).
struct PaceColumn: View, Equatable {
    /// All that it is given to draw from. Anything new that it is to draw goes in there, where
    /// `==` has it by itself (`PaceCardTests.aColumnIsAnotherWithAnotherEstimate`).
    let shown: PaceCard.Column
    /// A click on the forecast chip: every model beside it (0.9's "Compare models"). Without one
    /// the chip is only a chip (`shown.opensForecast`). Told the limit as this column has it when
    /// it is clicked. Nothing of the limit is kept in it: a closure is never the same as another,
    /// so `==` cannot look into it.
    private let onForecast: ((PaceCard.Limit) -> Void)?
    @State private var hovering = false
    @State private var sharing = false
    /// When an estimate that was shown stopped on its own: the reading is shown from then on.
    @State private var estimateEnded = Date.distantPast

    private static let chartHeight: CGFloat = 96

    /// `owner`: nil where it is said elsewhere, or there is only one.
    init(limit: PaceCard.Limit, owner: PaceCard.Account?, past: String?,
         onForecast: ((PaceCard.Limit) -> Void)? = nil) {
        shown = PaceCard.Column(limit: limit, owner: owner, past: past, opensForecast: onForecast != nil)
        self.onForecast = onForecast
    }

    nonisolated static func == (a: PaceColumn, b: PaceColumn) -> Bool { a.shown == b.shown }

    private var limit: PaceCard.Limit { shown.limit }
    private var past: String? { shown.past }

    var body: some View {
        // Read here, so that what it presents opens at once (AGENTS.md).
        let _ = sharing
        let now = max(PacerViewClock.minute.now, estimateEnded)
        let cycle = limit.cycle(at: now)
        let line = limit.chart(at: now)
        let readout = limit.readout(at: now)
        let estimateEnds = limit.estimateEnds(at: now)
        VStack(alignment: .leading, spacing: 8) {
            header(cycle, now)
            VStack(alignment: .leading, spacing: 0) {
                number(cycle, readout, now)
                age(cycle, readout)
            }
            chips(now)
            chart(cycle, line)
            // Held open, as it comes after the chart and everything below would move.
            if cycle?.isAwaiting == false {
                Text(past ?? " ")
                    .font(.system(size: 10))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onHover { hovering = $0 }
        // The daemon says when an estimate starts, moves or is replaced, but not when one stops.
        .task(id: estimateEnds) {
            guard let estimateEnds, let at = await PacerViewClock.waitUntil(estimateEnds) else { return }
            estimateEnded = at
        }
    }

    // MARK: - The line at the top

    private func header(_ cycle: DisplayCycle?, _ now: Date) -> some View {
        HStack(spacing: 8) {
            if limit.isActive {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: 6, height: 6)
                    .accessibilityLabel("Currently the active limit")
                    .help("Currently the active limit for this account")
            }
            Eyebrow(text: limit.name + (shown.owner.map { " · \($0)" } ?? ""))
            if shown.ownerIsSignedIn { SignedInChip() }
            if let severity = limit.severity {
                Chip(text: severity.word, tint: severity.band.color, size: .compact)
            }
            Spacer(minLength: 8)
            compareButton(cycle, now)
            shareButton(now)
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
    private func number(_ cycle: DisplayCycle?, _ readout: LiveReadout?, _ now: Date) -> some View {
        if let readout, let cycle, !cycle.isAwaiting {
            let even = cycle.paceFraction * 100
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                // A reading whole, an estimate with its decimal, in the colour of the number shown.
                // The hover is of the reading the caption below is of, on the same schedule.
                PacerMeterValue(readout, color: PaceBand(usedPct: readout.percent, paceEndPct: even).color)
                    .font(Self.bigFont)
                    .help(pacerMeterHelp(readout, now: now))
                Text("/")
                    .font(.system(size: 16))
                    .foregroundStyle(.tertiary)
                Text(Self.percent(even))
                    .font(.system(size: 16, weight: .medium, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
        } else if let readout, limit.resetsAt == nil {
            // No window runs, so there is no even pace.
            PacerMeterValue(readout, color: .secondary).font(Self.bigFont)
        } else if let readout, readout.isEstimate {
            // Started anew after the reading's reset, which nothing has read of yet: no even pace.
            PacerMeterValue(readout, color: UsageBand(percentage: readout.percent).color)
                .font(Self.bigFont)
                .help(pacerMeterHelp(readout, now: now))
        } else {
            big("--").foregroundStyle(.tertiary)
        }
    }

    private static let bigFont = Font.system(size: 26, weight: .semibold, design: .rounded)

    private func big(_ text: String) -> some View {
        Text(text)
            .font(Self.bigFont)
            .monospacedDigit()
    }

    private static func percent(_ value: Double) -> String {
        "\(SafeInt.value(value, rounding: .toNearestOrAwayFromZero))%"
    }

    /// What was last read, always: "estimate · Anthropic read 42% 3m ago" under an estimate, "read
    /// 3m ago" under a reading. Always as high as a line, as everything below moves with it.
    @ViewBuilder
    private func age(_ cycle: DisplayCycle?, _ readout: LiveReadout?) -> some View {
        Group {
            if let readAt = limit.readAt, let readout, cycle?.isAwaiting != true || readout.isEstimate {
                PacerMeterCaption(readout, readAt: readAt, help: staleHelp.map { help in { _ in help } })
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
            HStack(spacing: 6) {
                // The answer to "will I make it?", first: a point, the range in its tooltip. A
                // warning only where such a claim was right often enough before, and then "may".
                if let ahead = limit.atReset(at: now) {
                    let chip = ahead.chip(at: now, used: limit.used)
                    forecastChip(Chip(text: chip.text, tint: chip.band?.color ?? .secondary, size: .compact),
                                 help: ahead.help)
                }
                if let burn = limit.burn(at: now) {
                    Chip(text: burn, systemImage: "arrow.up.right", tint: .secondary, size: .compact)
                        .fixedSize()
                        .help("Over the last 30 minutes of readings.")
                }
                if limit.isFull(at: now) {
                    Chip(text: "at the limit", tint: UsageBand.red.color, size: .compact)
                        .fixedSize()
                        .help("You're at the top of this window — usage can't climb further until it resets.")
                }
                // Not a claim about now, as the others are: a reading, of when the meter fell. It
                // stays beside its ring also where the limit is not read any more.
                if let at = limit.resetEarly(at: now) { PacerLimitResetEarlyChip(at: at) }
            }
        }
    }

    /// Drawn the same either way: a click only opens the sheet behind it.
    @ViewBuilder
    private func forecastChip(_ chip: Chip, help: String) -> some View {
        if let onForecast {
            Button { onForecast(limit) } label: { chip }
                .buttonStyle(.plain)
                .fixedSize()
                .help("\(help) Click to compare models.")
        } else {
            chip.fixedSize().help(help)
        }
    }

    // MARK: - The chart

    @ViewBuilder
    private func chart(_ cycle: DisplayCycle?, _ line: PaceChartView.Data?) -> some View {
        if cycle?.isAwaiting == true {
            instead("Awaiting first sample of new cycle", "Pacer will plot the new cycle once a fresh sample arrives.")
        } else if let line {
            // Compared: this column is built again when its number moves, as the estimate between
            // two readings does every few seconds, and the line is of readings only.
            PaceChartView(data: line, style: .detailed).equatable().frame(height: Self.chartHeight)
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

    // MARK: - Every model

    /// 0.9's "Compare models": revealed on hover beside the share button. It is the way in that can
    /// be found, as the chip says nothing of being clickable, and the only one where the forecast is
    /// withheld: then the panel says why none is on the dashboard.
    @ViewBuilder
    private func compareButton(_ cycle: DisplayCycle?, _ now: Date) -> some View {
        if let onForecast, cycle?.isAwaiting == false, limit.chart(at: now) != nil {
            Button { onForecast(limit) } label: {
                Image(systemName: "chart.xyaxis.line")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Compare every forecast model's projection and its accuracy on your cycles")
            .opacity(hovering ? 1 : 0)
        }
    }

    // MARK: - The chart as a picture

    @ViewBuilder
    private func shareButton(_ now: Date) -> some View {
        if let picture = PaceSharePayload(limit, at: now) {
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
}
