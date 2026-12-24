import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// The dashboard's top strip: two different facts, and not one in two sizes. **Now** is what
/// happens, the cost of the last hour as a rate and the session that runs. **Today** is what it
/// came to.
struct NowStrip: View {
    /// Nil for all of them together.
    let account: String?
    let onToday: () -> Void
    /// With the session's id and the name of its project.
    let onSession: (String, String) -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            NowTile(account: account, onSession: onSession)
            TodayTile(account: account, onToday: onToday)
        }
    }
}

// MARK: - Now

private struct NowTile: View {
    let account: String?
    let onSession: (String, String) -> Void
    @State private var happening = Answer<HappeningNow>()

    var body: some View {
        let now = PacerViewClock.minute.now
        let shown = happening.value
        let session = shown?.running(at: now)
        StripTile(
            label: "Now",
            onTap: session.map { session in { onSession(session.id, session.project) } },
            tapHelp: "Open this session's details",
            header: { if let shown { FreshnessChip(shown: shown, now: now) } }
        ) {
            if let shown {
                if shown.tokens == 0 && shown.costUSD == 0 {
                    quiet(shown.last)
                } else {
                    rate(shown, session)
                }
            }
        }
        // The strip is above every card: the 29 points it grew by at each launch moved them all.
        .holdsHeight("now-tile", while: shown == nil)
        // By what the value is about: the question changes each minute, as the hour moves on.
        .opacity(shown == nil || shown?.account == account ? 1 : 0.5)
        .unlessRefused(happening.refusal)
        // Two questions, one over the hour's sessions, that an agent at work would have asked each
        // second: the rate of an hour moves little in a quarter of a minute, and that is the pace
        // of all that the Dashboard asks about today. The minute's own question is at once.
        .reads($happening, on: [.usage], for: HappeningNow.Question(account: account, minute: now),
               atMostEvery: .seconds(15)) {
            try await HappeningNow($0, $1)
        }
    }

    private func rate(_ shown: HappeningNow, _ session: HappeningNow.Session?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 2) {
                Text(pacerCost(shown.costUSD))
                    .font(.system(size: 32, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                PacerPricePendingMark(models: shown.pricePendingModels, size: 13)
                Text("/hr")
                    .font(.system(size: 18, weight: .medium, design: .rounded))
                    .foregroundStyle(.secondary)
            }
            .help("\(pacerCostExact(shown.costUSD)) over the last hour — \(pacerTokensExact(shown.tokens)) tokens, \(shown.requests) samples")
            line(shown, session)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private func line(_ shown: HappeningNow, _ session: HappeningNow.Session?) -> some View {
        if let session {
            HStack(spacing: 4) {
                Text("\(session.project) · \(session.length) session · \(pacerCost(session.costUSD))")
                    .truncationMode(.middle)
                PacerPricePendingMark(models: session.pricePendingModels)
            }
            .help("Session total \(pacerCostExact(session.costUSD)) since \(session.firstAt.formatted(date: .omitted, time: .shortened))")
        } else {
            Text("\(pacerTokens(shown.tokens)) tokens · \(shown.requests) sample\(shown.requests == 1 ? "" : "s") this hour")
        }
    }

    @ViewBuilder
    private func quiet(_ last: HappeningNow.Last?) -> some View {
        if let last {
            VStack(alignment: .leading, spacing: 4) {
                Text("Nothing running.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                PacerAgeLabel(last.at, help: { _ in pacerRelativeExact(last.at) }) { age in
                    Text("Last activity \(age)\(last.model.map { " — \(pacerModelDisplayName($0))" } ?? "").")
                }
                .font(.subheadline)
                .foregroundStyle(.tertiary)
            }
        } else {
            Text("Nothing yet. This tile fills in once you use Claude Code.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct FreshnessChip: View {
    let shown: HappeningNow
    let now: Date

    var body: some View {
        if shown.isLive(at: now) {
            Chip(text: "live", systemImage: "bolt.fill", tint: .yellow, size: .compact)
        } else if let last = shown.last?.at {
            PacerReadAge.label("last sample", last, help: { _ in pacerRelativeExact(last) })
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
        }
    }
}

// MARK: - Today

private struct TodayTile: View {
    let account: String?
    let onToday: () -> Void
    @State private var today = Answer<TodaysUse>()
    /// A setting, so asked when one changed, and not with what was used.
    @State private var budget = Answer<DayBudget>()
    /// Asked apart: the sum is needed each second, and this compares it with weeks of days.
    @State private var pace = Answer<TodaysPace>()
    /// Asked apart too: it changes with a reading of the limits, and not with each request.
    @State private var over = Answer<Overage>()
    /// Where today will likely end, where the engine says it.
    @State private var ahead = Answer<TodaysForecast>()

    var body: some View {
        let shown = today.value
        let remark = pace.isOfAnother ? nil : pace.value?.remark
        let overUSD = over.isOfAnother ? nil : over.value?.usd
        let byTonight = ahead.isOfAnother ? nil : shown.flatMap { ByTonight(ahead.value?.forecast, spent: $0.costUSD) }
        StripTile(label: "Today", onTap: onToday, tapHelp: "Open today's breakdown") {
            if let shown {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(pacerCost(shown.costUSD)).help(pacerCostExact(shown.costUSD))
                            .font(.system(size: 32, weight: .semibold, design: .rounded))
                            .monospacedDigit()
                            .lineLimit(1)
                            .minimumScaleFactor(0.7)
                        PacerPricePendingMark(models: shown.unpricedModels, size: 13)
                    }
                    // Always as high as a chip: it comes after the number, and all the cards below
                    // would move down with it.
                    ZStack(alignment: .leading) {
                        Chip(text: "·", systemImage: "circle", tint: .clear, size: .compact)
                            .hidden()
                            .accessibilityHidden(true)
                        HStack(spacing: 6) {
                            if let remark { RemarkChip(remark: remark, size: .compact).fixedSize() }
                            if let overUSD {
                                Chip(text: "+\(pacerCost(overUSD)) over", systemImage: "plus.forwardslash.minus",
                                     tint: .orange, size: .compact)
                                    .fixedSize()
                                    .help("Over the included quota by \(pacerCostExact(overUSD))")
                            }
                            Text("\(pacerTokens(Int64(shown.tokens))) tokens")
                                .font(.system(size: 11, weight: .medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .help("\(pacerTokensExact(Int64(shown.tokens))) tokens")
                        }
                    }
                    Spacer(minLength: 0)
                    if let byTonight {
                        SpendProgressBar(spent: shown.costUSD, projected: byTonight.projectedUSD,
                                         projectedLabel: byTonight.label, help: byTonight.help)
                    }
                    if let budget = budget.value?.usd { BudgetBar(spent: shown.costUSD, budget: budget) }
                }
            }
        }
        // These answers change its height, the row of chips being always as high as one: the bar
        // comes with the forecast. Until the first of each is there, the tile keeps the height of
        // the last time.
        .holdsHeight("today-tile", while: shown == nil || (ahead.value == nil && ahead.refusal == nil)
            || (budget.value == nil && budget.refusal == nil))
        .opacity(today.isOfAnother ? 0.5 : 1)
        .unlessRefused(today.refusal)
        // At the pace of today's cards below it, which add up to it: an agent at work has
        // something used every few seconds, and "$41.20" a quarter of a minute old is today's sum.
        .reads($today, on: [.usage], for: TodaysUse.Question(account: account), atMostEvery: .seconds(15)) {
            try await TodaysUse($0, $1, now: PacerClock.now)
        }
        .reads($budget, on: [.settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in try await DayBudget(daemon) }
        .reads($pace, on: [.usage], for: account, atMostEvery: .seconds(30)) { try await TodaysPace($0, account: $1) }
        // The engine works it out again as the day's use changes, and says so.
        .reads($ahead, on: [.usage], for: account, atMostEvery: .seconds(30)) {
            try await TodaysForecast($0, account: $1)
        }
        // Of the one signed in where all are shown: a switch of the login is `accounts`, and
        // there at once. What was spent beyond the plan comes with the answers of the provider's
        // own server, and the readings that sessions tell of every few seconds have nothing of it.
        .reads($over, on: [.limits, .accounts], for: account, atMostEvery: .seconds(30), butSoonOn: [.accounts]) {
            try await Overage($0, account: $1)
        }
    }
}

/// What stands out, as a chip with its sentence behind it.
struct RemarkChip: View {
    let remark: Remark
    var size: Chip.Size = .regular

    var body: some View {
        Chip(text: remark.text, systemImage: remark.symbol, tint: remark.tint, size: size).help(remark.help)
    }
}

/// What was spent of what may be spent in a day: green, orange from 80%, red from 100%.
private struct BudgetBar: View {
    let spent: Double
    let budget: Double

    var body: some View {
        let share = spent / budget
        let tint: Color = share >= 1 ? .red : share >= 0.8 ? .orange : .green
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 4) {
                Text("\(pacerCost(spent)) / \(pacerCost(budget))")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .help("\(pacerCostExact(spent)) of \(pacerCostExact(budget)) daily budget")
                Spacer(minLength: 0)
                Text("\(SafeInt.value(share * 100, rounding: .toNearestOrAwayFromZero))%")
                    .font(.system(size: 10, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(tint)
            }
            GeometryReader { space in
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: 2).fill(Color.primary.opacity(0.08))
                    RoundedRectangle(cornerRadius: 2).fill(tint)
                        .frame(width: space.size.width * min(1, max(0, share)))
                }
            }
            .frame(height: 4)
        }
    }
}

// MARK: - The surface of a tile

/// Looks like a card, with its name as a small line at the top. One that can be clicked has a ring
/// and an arrow while the pointer is over it.
private struct StripTile<Header: View, Content: View>: View {
    let label: String
    let onTap: (() -> Void)?
    let tapHelp: String
    @ViewBuilder let header: () -> Header
    @ViewBuilder let content: () -> Content
    @State private var hovering = false
    /// Set by `holdsHeight` while the tile waits for its first answer of a run.
    @Environment(\.pacerCardHeldHeight) private var heldHeight

    init(
        label: String, onTap: (() -> Void)?, tapHelp: String,
        @ViewBuilder header: @escaping () -> Header = { EmptyView() },
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.label = label
        self.onTap = onTap
        self.tapHelp = tapHelp
        self.header = header
        self.content = content
    }

    var body: some View {
        Group {
            if let onTap {
                Button(action: onTap) { surface.contentShape(Rectangle()) }
                    .buttonStyle(.plain)
                    .onHover { hovering = $0 }
                    .help(tapHelp)
            } else {
                surface
            }
        }
        // When the session under the pointer ends, the button goes and nothing says that the
        // pointer left. The next session's tile would begin with a ring.
        .onChange(of: onTap == nil) { _, isPlain in if isPlain { hovering = false } }
    }

    private var surface: some View {
        let shape = RoundedRectangle(cornerRadius: PacerDesign.cardCornerRadius, style: .continuous)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Eyebrow(text: label)
                Spacer(minLength: 8)
                header()
                if onTap != nil {
                    Image(systemName: "arrow.up.right.circle.fill")
                        .font(.system(size: 12))
                        .foregroundStyle(.tertiary)
                        .opacity(hovering ? 1 : 0)
                }
            }
            content()
            // So that both tiles are as high as the higher one.
            Spacer(minLength: 0)
        }
        .environment(\.pacerCardHeldHeight, nil)
        .padding(PacerDesign.cardPadding)
        .frame(maxWidth: .infinity, minHeight: max(116, heldHeight ?? 0), alignment: .topLeading)
        .background(shape.fill(PacerDesign.cardBackground))
        .overlay(shape.stroke(
            onTap != nil && hovering ? Color.accentColor.opacity(0.45) : PacerDesign.cardStroke, lineWidth: 1))
    }
}
