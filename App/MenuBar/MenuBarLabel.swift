import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// What stands in the menu bar: the chips that were chosen in Settings, in their order.
///
/// It is always there, so it must cost nothing while nothing it shows changes: what is drawn is
/// `MenuBarLine`, and macOS draws the status item again only when that is another one.
struct MenuBarLabel: View {
    let scope: UsageScope
    /// Called with what hovering says, at first and whenever that changes. AppKit shows it, as a
    /// `.help()` in the menu bar shows nothing on macOS 26 and later.
    let tell: (String) -> Void

    @State private var limits = Answer<ShownLimits>()
    @State private var today = Answer<TodaysUse>()

    init(scope: UsageScope = .shared, tell: @escaping (String) -> Void = { _ in }) {
        self.scope = scope
        self.tell = tell
    }

    var body: some View {
        MainThreadTrail.mark("menu bar label")
        let settings = MenuBarLabelSettings.shared.values
        let chips = MenuBarChipItem.parseList(settings.chips)
        let account = scope.accountId
        // A number that is another account's by now is worse than none.
        let line = MenuBarLine(
            settings: settings, limits: limits.isOfAnother ? nil : limits.value,
            today: today.isOfAnother ? nil : today.value, now: PacerViewClock.minute.now)
        let showsToday = chips.contains { [.fixed(.todayCost), .fixed(.todayTokens), .fixed(.activeModel)].contains($0) }
        return Chips(items: line.items).equatable()
            .onChange(of: line.tooltip, initial: true) { _, tooltip in tell(tooltip) }
            .reads($limits, on: [.limits, .accounts],
                   for: ShownLimits.Question(account: account, pinned: chips.compactMap(\.pinnedAccountId))) {
                try await ShownLimits($0, $1)
            }
            .background {
                // Most people have no such chip, and then nothing is asked.
                if showsToday {
                    Color.clear.reads($today, on: [.usage], for: TodaysUse.Question(account: account)) {
                        try await TodaysUse($0, $1)
                    }
                }
            }
    }
}

/// No animation: the status item is drawn again for every frame of one.
private struct Chips: View, Equatable {
    nonisolated let items: [MenuBarLine.Item]

    nonisolated static func == (a: Chips, b: Chips) -> Bool { a.items == b.items }

    var body: some View {
        HStack(spacing: 6) {
            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                chip(item)
            }
        }
    }

    @ViewBuilder
    private func chip(_ item: MenuBarLine.Item) -> some View {
        switch item {
        case let .symbol(name, band):
            // In one solid tint, as Battery and Wi-Fi are.
            Image(systemName: name)
                .symbolRenderingMode(.monochrome)
                .foregroundStyle(Self.tint(band))
        case let .rings(used):
            let size: CGFloat = used.count > 2 ? 17 : 14
            ActivityRings(rings: used.map { used in
                guard let used else { return ActivityRings.Ring(progress: 0, color: .secondary) }
                return ActivityRings.Ring(progress: used / 100, color: UsageBand(percentage: used).color)
            })
            .frame(width: size, height: size)
        case let .percent(prefix, used):
            // Coloured only when it is nearly full: the icon is what carries the colour.
            Text((prefix ?? "") + (used.map(pacerWholePercent) ?? "—"))
                .monospacedDigit()
                .foregroundStyle(used.map { UsageBand(percentage: $0).valueTextColor } ?? .secondary)
        case let .text(text):
            Text(text)
                .monospacedDigit()
                .foregroundStyle(.primary)
        }
    }

    /// Nothing wrong has no colour, so that Pacer stands there as its neighbours do. Nothing read
    /// is grey, as "—" is.
    private static func tint(_ band: UsageBand?) -> Color {
        switch band {
        case nil: .secondary
        case .green: .primary
        case .yellow: .yellow
        case .orange: .orange
        case .red: .red
        }
    }
}
