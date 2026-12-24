import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What drops down from the menu bar, above the items to open, set up and quit Pacer:
///
///     work • signed in
///     5H    [▓░···|·········]            1%
///     7D    [▓▓▓▓▓▓▒|▓▓▓░···]  read 54% 54.8%
///     FABLE [····|··········]          idle
///     5-hour resets in 4 hr · weekly resets in 3 days
///     ─────────────────────────────
///     Today                  $650.12
///     Outlook       ≈$900 by tonight
///
/// An account with a bar for each of its limits. The bar says how much is used, its tick where an
/// even pace would be by now, and the line below when the limits that matter start anew, and where
/// the most used one will likely be by then, or that one may be reached first (`MenuBlock.ahead`).
/// Between two readings the daemon's estimate is the number, with its decimal, and a lighter tail
/// of the bar past the reading; what was read is said beside it, as a menu shows no tooltips.
///
/// It is there also while the menu is closed, since the menu takes its size as it opens. What can
/// change that size is read all the time, and what cannot, at the opening.
struct MenuDropdown: View {
    let scope: UsageScope
    /// The menu's own draws only while it is open. A render has no menu.
    let isInMenu: Bool
    /// Drawn in place of what the daemon says: made-up limits for a picture (`LiveRenderMode`).
    let sample: [MenuBlock]?

    @State private var accounts = Answer<[MenuBlock]>()
    @State private var today = Answer<TodaysUse>()
    @State private var outlook = Answer<TodaysOutlook>()
    /// When an estimate that was drawn stopped on its own, as the label has it.
    @State private var estimateEnded = Date.distantPast

    static let width: CGFloat = 300

    init(scope: UsageScope = .shared, isInMenu: Bool = false, sample: [MenuBlock]? = nil) {
        self.scope = scope
        self.isInMenu = isInMenu
        self.sample = sample
    }

    var body: some View {
        MainThreadTrail.mark("menu dropdown")
        let menu = StatusMenuOpening.shared
        let isOpen = menu.isOpen || !isInMenu
        let account = scope.accountId
        // The minute's tick can be from before this opening.
        let now = max(PacerViewClock.minute.now, PacerClock.now, estimateEnded)
        let blocks = sample ?? accounts.value ?? [.unread]
        let labels = BarLabel.all(of: blocks)
        // One column for "read 42%" in every row, so that the bars of a menu end where the others do.
        let besides = blocks.flatMap(\.windows).compactMap { $0.fuelRow(now: now).readout?.readBeside }
        let estimateEnds = blocks.flatMap(\.windows).compactMap { window in
            window.fuelRow(now: now).estimate == nil ? nil : window.live?.until
        }.min()
        let used = today.isOfAnother ? nil : today.value
        let ahead = outlook.isOfAnother ? nil : outlook.value
        let layout = blocks.map { block in
            MenuDropdownDrawing.Block(
                id: block.id, header: BlockRows.hasHeader(block, now: now), windows: block.windows.map(\.key),
                caption: !MenuBarWindows.caption(block.windows, now: now).isEmpty)
        }
        return Drawn(drawing: MenuDropdownDrawing(isOpen: isOpen, opening: menu.count, layout: layout)) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(blocks.enumerated()), id: \.element.id) { index, block in
                    BlockRows(block: block, labels: labels, besides: besides, now: now).padding(.top, index == 0 ? 0 : 12)
                }
                Divider().padding(.vertical, 8)
                VStack(alignment: .leading, spacing: 4) {
                    TodayRow(used: used)
                    // Always there, "—" until it is read: the menu takes its size as it opens.
                    OutlookRow(outlook: ahead ?? .unknown)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(width: Self.width, alignment: .leading)
        }
        .equatable()
        .reads($accounts, on: [.limits, .accounts], for: MenuBlock.Question(scope: account, opening: menu.count),
               atMostEvery: isOpen ? .seconds(1) : .seconds(60)) {
            try await MenuBlock.read($0, $1)
        }
        .reads($today, on: isOpen ? [.usage] : [], for: TodaysUse.Question(account: account, opening: menu.count),
               atMostEvery: .seconds(1)) {
            try await TodaysUse($0, $1)
        }
        .reads($outlook, on: isOpen ? [.usage] : [], for: TodaysOutlook.Question(account: account, opening: menu.count),
               atMostEvery: .seconds(5)) {
            try await TodaysOutlook($0, $1)
        }
        // Only while it is open: each opening draws as of then.
        .task(id: isOpen ? estimateEnds : nil) {
            guard isOpen, let end = estimateEnds, let at = await PacerViewClock.waitUntil(end) else { return }
            estimateEnded = at
        }
    }
}

/// The account blocks alone, as the menu draws them, of made-up accounts: for pictures.
struct MenuBlocksPicture: View {
    let blocks: [MenuBlock]
    let now: Date

    var body: some View {
        let labels = BarLabel.all(of: blocks)
        let besides = blocks.flatMap(\.windows).compactMap { $0.fuelRow(now: now).readout?.readBeside }
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(blocks.enumerated()), id: \.element.id) { index, block in
                BlockRows(block: block, labels: labels, besides: besides, now: now).padding(.top, index == 0 ? 0 : 12)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(width: MenuDropdown.width, alignment: .leading)
    }
}

/// One account.
private struct BlockRows: View {
    let block: MenuBlock
    /// Of every block, for the column of the labels.
    let labels: [BarLabel]
    /// Every "read 42%" of the menu, for the column beside the numbers.
    let besides: [String]
    let now: Date

    /// A name to say, or a login that ends within the day: somebody with one account sees that too.
    static func hasHeader(_ block: MenuBlock, now: Date) -> Bool {
        block.name != nil || block.loginChip(at: now) != nil
    }

    var body: some View {
        let caption = MenuBarWindows.caption(block.windows, now: now)
        VStack(alignment: .leading, spacing: 5) {
            if Self.hasHeader(block, now: now) { header(block.name, login: block.loginChip(at: now)) }
            ForEach(block.windows) { window in
                LimitRow(window: window, fuel: window.fuelRow(now: now), labels: labels, besides: besides, now: now)
            }
            if !caption.isEmpty {
                Self.line(caption, block.ahead(now: now))
                    .font(.system(size: 10.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .padding(.top, 1)
            }
        }
    }

    /// The caption, and after it what the forecast adds: a warning in orange, where one is backed.
    private static func line(_ caption: String, _ ahead: MenuBlock.Ahead?) -> Text {
        guard let ahead else { return Text(caption) }
        let more = Text(ahead.words)
        return Text(caption + " · ") + (ahead.isWarning ? more.foregroundStyle(UsageBand.red.color) : more)
    }

    /// "work • signed in", "work • Desktop", "work · not signed in", or just the name, as 0.9. The
    /// green dot is for an account in use, also by Claude Desktop alone. After it, that its login
    /// ends within the day, or that it is signed out, in the colour of the limits' ramp.
    private func header(_ name: String?, login: PacerLoginChip?) -> some View {
        let inUse = block.inUse
        return HStack(spacing: 5) {
            if !inUse.isEmpty {
                Circle().fill(.green).frame(width: 6, height: 6)
            }
            if let name { Text(name).font(.system(size: 12, weight: .semibold)) }
            if !inUse.isEmpty {
                Text(inUse.joined(separator: " · "))
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            if block.signedIn == false {
                Text("not signed in")
                    .font(.system(size: 12))
                    .foregroundStyle(.orange)
            }
            if let login {
                Text(login.text)
                    .font(.system(size: 12))
                    .foregroundStyle(login.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .lineLimit(1)
        .padding(.bottom, 1)
        // How to sign in again is what can be done about it.
        .pacerToolTip(login?.help ?? Self.help(block.signedIn))
    }

    private static func help(_ signedIn: Bool?) -> String {
        switch signedIn {
        case nil: ""
        case true?: "These limits belong to the account Claude Code is using."
        case false?: "Pacer is scoped to this account, but Claude Code is signed into a different one — "
            + "your next message is billed elsewhere."
        }
    }
}

/// A label in the column before the bars, as it is drawn: the dot of the limit that binds takes
/// room too.
private struct BarLabel: Hashable {
    let text: String
    let binds: Bool

    init(_ window: MenuBarWindowItem) {
        text = window.barLabel
        binds = window.isActive
    }

    /// Each that the menu draws, once, in an order that stays.
    static func all(of blocks: [MenuBlock]) -> [BarLabel] {
        Set(blocks.flatMap { $0.windows.map(BarLabel.init) })
            .sorted { ($0.text, $0.binds ? 0 : 1) < ($1.text, $1.binds ? 0 : 1) }
    }
}

private struct BarLabelText: View {
    let label: BarLabel
    /// Only one that is seen has its tooltip, which is a view of AppKit's.
    var isSeen = true

    var body: some View {
        HStack(spacing: 3) {
            // Of the limits of single models, the one that stops somebody now.
            if label.binds {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: 5, height: 5)
                    .pacerToolTip(isSeen ? "Currently in effect" : "")
            }
            Text(label.text)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(.secondary)
                .tracking(0.4)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
        }
    }
}

private struct LimitRow: View {
    let window: MenuBarWindowItem
    let fuel: MenuBarFuelRow
    let labels: [BarLabel]
    let besides: [String]
    let now: Date

    var body: some View {
        HStack(spacing: 8) {
            // As wide as the widest label of the menu, so that each bar begins where the others do
            // and a model's name, "SONNET 5.5", is not cut. 0.9's 38 pt is the least. A name that
            // would leave the bar too little shrinks, as there all did.
            ZStack(alignment: .leading) {
                ForEach(labels, id: \.self) { BarLabelText(label: $0, isSeen: false).hidden() }
                BarLabelText(label: BarLabel(window))
            }
            .frame(minWidth: 38, alignment: .leading)
            PacerFuelBar(reading: fuel.filled, estimate: fuel.estimate, pace: fuel.pace)
            if !besides.isEmpty { beside }
            value.frame(minWidth: 44, alignment: .trailing)
        }
    }

    /// "read 42%" beside an estimate, as wide as the widest of the menu, so that each bar ends where
    /// the others do.
    private var beside: some View {
        ZStack(alignment: .trailing) {
            ForEach(Array(Set(besides)).sorted(), id: \.self) { Self.besideText($0).hidden() }
            Self.besideText(fuel.readout?.readBeside ?? "")
        }
    }

    private static func besideText(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 10).monospacedDigit())
            .foregroundStyle(.tertiary)
            .lineLimit(1)
            .fixedSize()
    }

    /// Without a colour: the bar beside it has one, of the pace, and two could disagree.
    @ViewBuilder
    private var value: some View {
        switch fuel.value {
        case .noReading:
            Text("—")
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.tertiary)
                .pacerToolTip("No reading yet")
        case .idle:
            Text("idle")
                .font(.system(size: 12))
                .foregroundStyle(.tertiary)
        case .percent(let percent):
            // A reading whole, an estimate with its decimal (`PacerMeterValue`).
            PacerMeterValue(fuel.readout?.percent ?? percent, isEstimate: fuel.estimate != nil)
                .font(.system(size: 12, weight: .semibold).monospacedDigit())
                .fixedSize()
                .pacerToolTip(fuel.readout.map { pacerMeterHelp($0, now: now) } ?? "")
        }
    }
}

private struct TodayRow: View {
    let used: TodaysUse?

    var body: some View {
        HStack(spacing: 4) {
            Text("Today").font(.system(size: 12))
            Spacer()
            PacerPricePendingMark(models: used?.unpricedModels ?? [], size: 10, menuBar: true)
            // "—" until it was read: "$0.00" would be a claim.
            Text(used.map { pacerCost($0.costUSD) } ?? "—")
                .font(.system(size: 13, weight: .semibold, design: .rounded))
                .monospacedDigit()
                .pacerToolTip(used.map { pacerCostExact($0.costUSD) } ?? "")
        }
    }
}

/// "≈$900 by tonight" where the engine says it, where today stands among one's days before that,
/// as 0.9's Outlook row. The range behind the point is its tooltip.
private struct OutlookRow: View {
    let outlook: TodaysOutlook

    var body: some View {
        HStack(spacing: 8) {
            Text("Outlook")
                .font(.system(size: 12))
                .frame(width: 48, alignment: .leading)
            Spacer()
            Text(outlook.value)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .pacerToolTip(outlook.help)
        }
    }
}

/// What is drawn, skipped while the menu is closed (`MenuDropdownDrawing`). All that it shows is
/// read in `MenuDropdown.body`: a read in the closure would be this view's own, and draw past it.
private struct Drawn<Content: View>: View, Equatable {
    nonisolated let drawing: MenuDropdownDrawing
    @ViewBuilder let content: () -> Content

    nonisolated static func == (a: Self, b: Self) -> Bool { a.drawing == b.drawing }

    var body: some View { content() }
}
