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
    /// Drawn in place of what the daemon says: made-up limits for a picture (`LiveRenderMode`),
    /// with chips of its own.
    let sample: ShownLimits?
    let sampleSettings: MenuBarLabelSettings.Values?

    @State private var limits = Answer<ShownLimits>()
    @State private var today = Answer<TodaysUse>()
    /// When an estimate that was drawn stopped on its own: the reading is drawn from then on, also
    /// where the daemon says nothing new and the minute has not ticked yet.
    @State private var estimateEnded = Date.distantPast

    init(scope: UsageScope = .shared, sample: ShownLimits? = nil, sampleSettings: MenuBarLabelSettings.Values? = nil,
         tell: @escaping (String) -> Void = { _ in }) {
        self.scope = scope
        self.sample = sample
        self.sampleSettings = sampleSettings
        self.tell = tell
    }

    var body: some View {
        MainThreadTrail.mark("menu bar label")
        let settings = sampleSettings ?? MenuBarLabelSettings.shared.values
        let chips = MenuBarChipItem.parseList(settings.chips)
        let account = scope.accountId
        // A number that is another account's by now is worse than none.
        let line = MenuBarLine(
            settings: settings, limits: sample ?? (limits.isOfAnother ? nil : limits.value),
            today: today.isOfAnother ? nil : today.value, now: max(PacerViewClock.minute.now, estimateEnded))
        let showsToday = chips.contains { [.fixed(.todayCost), .fixed(.todayTokens), .fixed(.activeModel)].contains($0) }
        return Chips(items: line.items).equatable()
            .onChange(of: line.tooltip, initial: true) { _, tooltip in tell(tooltip) }
            // The daemon says when an estimate starts, moves or is replaced, but not when one just
            // stops: the one redraw that nothing asks for.
            .task(id: line.estimateEnds) {
                guard let end = line.estimateEnds, let at = await PacerViewClock.waitUntil(end) else { return }
                estimateEnded = at
            }
            .reads($limits, on: [.limits, .accounts],
                   for: ShownLimits.Question(account: account, pinned: chips.compactMap(\.pinnedAccountId))) {
                try await ShownLimits($0, $1)
            }
            .background {
                // Most people have no such chip, and then nothing is asked.
                if showsToday {
                    // With the Dashboard's sum, so that the two are one question to the engine.
                    Color.clear.reads($today, on: [.usage], for: TodaysUse.Question(account: account),
                                      atMostEvery: .seconds(15)) {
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
        case let .percent(prefix, used, isEstimate):
            // Coloured only when it is nearly full: the icon is what carries the colour. An estimate
            // has its decimal, "5h 42.6%", and the colour of that number.
            if let used {
                PacerMeterValue(used, isEstimate: isEstimate, color: UsageBand(percentage: used).valueTextColor,
                                prefix: prefix ?? "")
            } else {
                Text((prefix ?? "") + "—")
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
            }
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
