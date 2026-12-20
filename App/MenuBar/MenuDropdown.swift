import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What drops down from the menu bar, above the items to open, set up and quit Pacer:
///
///     work • signed in
///     5H    [▓░···|·········]     1%
///     7D    [▓▓▓▓▓▓|▓▓▓░····]    54%
///     FABLE [····|··········]   idle
///     5-hour resets in 4 hr · weekly resets in 3 days
///     ─────────────────────────────
///     Today                  $650.12
///
/// An account with a bar for each of its limits. The bar says how much is used, its tick where an
/// even pace would be by now, and the line below when the limits that matter start anew.
///
/// It is there also while the menu is closed, since the menu takes its size as it opens. What can
/// change that size is read all the time, and what cannot, at the opening.
struct MenuDropdown: View {
    let scope: UsageScope
    /// The menu's own draws only while it is open. A render has no menu.
    let isInMenu: Bool

    @State private var accounts = Answer<[MenuBlock]>()
    @State private var today = Answer<TodaysUse>()

    static let width: CGFloat = 300

    init(scope: UsageScope = .shared, isInMenu: Bool = false) {
        self.scope = scope
        self.isInMenu = isInMenu
    }

    var body: some View {
        MainThreadTrail.mark("menu dropdown")
        let menu = StatusMenuOpening.shared
        let isOpen = menu.isOpen || !isInMenu
        let account = scope.accountId
        // The minute's tick can be from before this opening.
        let now = max(PacerViewClock.minute.now, PacerClock.now)
        let blocks = accounts.value ?? [.unread]
        let used = today.isOfAnother ? nil : today.value
        let layout = blocks.map { block in
            MenuDropdownDrawing.Block(
                id: block.id, header: block.name != nil, windows: block.windows.map(\.key),
                caption: !MenuBarWindows.caption(block.windows, now: now).isEmpty)
        }
        return Drawn(drawing: MenuDropdownDrawing(isOpen: isOpen, opening: menu.count, layout: layout)) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(blocks.enumerated()), id: \.element.id) { index, block in
                    BlockRows(block: block, now: now).padding(.top, index == 0 ? 0 : 12)
                }
                Divider().padding(.vertical, 8)
                TodayRow(used: used)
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
        .reads($today, on: isOpen ? [.usage] : [], for: TodaysUse.Question(account: account, opening: menu.count)) {
            try await TodaysUse($0, $1)
        }
    }
}

/// One account.
private struct BlockRows: View {
    let block: MenuBlock
    let now: Date

    var body: some View {
        let caption = MenuBarWindows.caption(block.windows, now: now)
        VStack(alignment: .leading, spacing: 5) {
            if let name = block.name { header(name) }
            ForEach(block.windows) { window in
                LimitRow(window: window, fuel: window.fuelRow(now: now), now: now)
            }
            if !caption.isEmpty {
                Text(caption)
                    .font(.system(size: 10.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .padding(.top, 1)
            }
        }
    }

    private func header(_ name: String) -> some View {
        HStack(spacing: 5) {
            if block.signedIn == true {
                Circle().fill(.green).frame(width: 6, height: 6)
            }
            Text(name).font(.system(size: 12, weight: .semibold))
            if let signedIn = block.signedIn {
                Text(signedIn ? "signed in" : "not signed in")
                    .font(.system(size: 12))
                    .foregroundStyle(signedIn ? AnyShapeStyle(.secondary) : AnyShapeStyle(.orange))
            }
            Spacer(minLength: 0)
        }
        .lineLimit(1)
        .padding(.bottom, 1)
        .pacerToolTip(Self.help(block.signedIn))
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

private struct LimitRow: View {
    let window: MenuBarWindowItem
    let fuel: MenuBarFuelRow
    let now: Date

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 3) {
                // Of the limits of single models, the one that stops somebody now.
                if window.isActive {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: 5, height: 5)
                        .pacerToolTip("Currently in effect")
                }
                Text(window.barLabel)
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.secondary)
                    .tracking(0.4)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            .frame(width: 38, alignment: .leading)
            PacerFuelBar(reading: fuel.filled, pace: fuel.pace)
            value.frame(minWidth: 44, alignment: .trailing)
        }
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
            Text(pacerWholePercent(percent))
                .font(.system(size: 12, weight: .semibold).monospacedDigit())
                .fixedSize()
                .pacerToolTip(window.sampledAt.map { "read \(PacerReadAge.string($0, now: now))" } ?? "")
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

/// What is drawn, skipped while the menu is closed (`MenuDropdownDrawing`). All that it shows is
/// read in `MenuDropdown.body`: a read in the closure would be this view's own, and draw past it.
private struct Drawn<Content: View>: View, Equatable {
    nonisolated let drawing: MenuDropdownDrawing
    @ViewBuilder let content: () -> Content

    nonisolated static func == (a: Self, b: Self) -> Bool { a.drawing == b.drawing }

    var body: some View { content() }
}
