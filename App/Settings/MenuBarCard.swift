import PacerClient
import PacerCore
import PacerFeed
import PacerUI
import SwiftUI

/// Which chips stand in the menu bar, in which order, and what its icon shows.
///
/// A list of chips and not a choice of a few styles, so that everybody puts together what they
/// want to see at a glance.
struct MenuBarCard: View {
    /// The engine's settings, of which this card shows and changes `menubar`: it goes with the person
    /// to their next computer, and can be in their settings file. The label follows it from the
    /// engine (`AppSettingsFollower`).
    @State private var read = Answer<SaidSettings>()
    @State private var edits = SettingEdits.ofTheApp()

    /// What there is to choose from: the limits of the account that is signed in, and not of the one
    /// that the window shows, as these are about the menu bar. And every account, for its own chips.
    @State private var choices = Answer<MenuBarChoices>()
    private var windows: [MenuBarWindowItem] { choices.value?.windows ?? MenuBarWindows.unread }
    private var accounts: [MenuBarChoices.Account] { choices.value?.accounts ?? [] }

    /// What the menu bar shows: what was just chosen here, or the engine's, or until that was read
    /// what the label draws.
    private var look: MenuBarLabelSettings.Values {
        // An engine with no such setting (an older one): the label draws this look, so the card does.
        guard let settings = read.value, settings[.menuBar] != nil else { return MenuBarLabelSettings.shared.values }
        return MenuBarSetting.values(edits.value(.menuBar, in: settings))
    }

    /// The chips in their order, fixed and scoped.
    private var enabledOrder: [PacerSettings.MenuBarChipItem] { PacerSettings.MenuBarChipItem.parseList(look.chips) }

    /// The activity-ring window keys, outer → inner, deduped and at most three. None is the default
    /// two-ring set (5-hour + 7-day), so the rings icon is never blank. Resolution against the live
    /// window set, skipping vanished windows, is `MenuBarWindows.resolveRingWindows`.
    private var ringOrder: [String] {
        let keys = Self.rings(look.ringWindows.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) })
        return keys.isEmpty ? MenuBarWindows.defaultRingWindowKeys : keys
    }

    private var iconRaw: String { look.iconStyle }
    private var iconDriverRaw: String { look.iconDriver }

    private var iconStyle: PacerSettings.MenuBarIconStyle {
        PacerSettings.MenuBarIconStyle(rawValue: iconRaw) ?? .gaugeNeedle
    }

    /// Windows still available to add as a ring (not already selected, and only
    /// while under the 3-ring cap).
    private var addableRingWindows: [MenuBarWindowItem] {
        guard ringOrder.count < MenuBarWindows.maxRingWindows else { return [] }
        let chosen = Set(ringOrder)
        return windows.filter { !chosen.contains($0.key) }
    }

    /// Driver-picker selection. An empty one is the 5-hour key, so the picker shows a real row
    /// (there is no "Auto" row anymore); writing back stores the chosen window key.
    private var driverSelection: Binding<String> {
        Binding(
            get: { iconDriverRaw.isEmpty ? MenuBarWindows.defaultDriverKey : iconDriverRaw },
            set: { driver in write { $0.iconDriver = driver } }
        )
    }

    private var styleSelection: Binding<String> {
        Binding(get: { iconRaw }, set: { style in write { $0.iconStyle = style } })
    }

    /// Whether to show the "…falls back to the 5-hour window" note: only when
    /// the chosen driver is a scoped per-model window (the one kind that can
    /// disappear) or has already vanished. The fixed 5h/7d never drop out.
    private var showsDriverFallbackNote: Bool {
        let key = driverSelection.wrappedValue
        if !MenuBarWindows.driverIsResolvable(key: key, windows: windows) { return true }
        return windows.first(where: { $0.key == key })?.isScoped ?? false
    }

    /// Built-in chips not currently enabled — the fixed half of the "Add" list.
    private var addableFixedChips: [PacerSettings.MenuBarChip] {
        let enabled = Set(enabledOrder)
        return PacerSettings.MenuBarChip.defaultOrder
            .filter { !enabled.contains(.fixed($0)) }
    }

    /// Live scoped per-model windows not already enabled — the dynamic half of
    /// the "Add" list ("Fable %", "Haiku %", …). Drawn straight from the active
    /// account's latest poll, so it's fully dynamic and account-scoped: no
    /// model names are hardcoded and a window Anthropic adds appears here with
    /// zero code change.
    private var addableScopedWindows: [MenuBarWindowItem] {
        let enabled = Set(enabledOrder)
        return windows.filter {
            $0.isScoped && !enabled.contains(.scoped(identity: $0.key))
        }
    }

    /// A chip per account per fixed window, minus what is already enabled.
    ///
    /// Two 5-hour windows are two caps on two clocks and have no number together. So somebody with
    /// several accounts says which one belongs up there, one window at a time.
    private var addableAccountChips: [PacerSettings.MenuBarChipItem] {
        guard accounts.count > 1 else { return [] }
        let enabled = Set(enabledOrder)
        return accounts.flatMap { account in
            // A 5-hour chip would read blank forever for an account without that limit.
            let windows = account.hasFiveHour
                ? [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay] : [RateLimitWindowName.sevenDay]
            return windows.map { PacerSettings.MenuBarChipItem.account(accountId: account.id, window: $0) }
        }.filter { !enabled.contains($0) }
    }

    /// Whether the "Add" section has anything to show.
    private var hasAddableChips: Bool {
        !addableFixedChips.isEmpty || !addableScopedWindows.isEmpty
            || !addableAccountChips.isEmpty
    }

    private var iconIsEnabled: Bool {
        enabledOrder.contains(.fixed(.icon))
    }

    /// SF Symbol anchoring a scoped-window chip row (a per-model % window).
    private static let scopedChipSymbol = "percent"

    /// Resolved display data for one enabled chip row (fixed or scoped),
    /// computed against the live window set so a scoped chip shows its name +
    /// current %, or a "paused" note when its window isn't currently reported
    /// (dormant — consistent with the scoped-alerts UI).
    private func rowInfo(for item: PacerSettings.MenuBarChipItem) -> ChipRowInfo {
        switch item {
        case .fixed(let chip):
            return ChipRowInfo(symbol: chip.symbolName, title: chip.label,
                               subtitle: chip.blurb, isDormant: false)
        case .account(let accountId, let key):
            let name = accounts.first { $0.id == accountId }?.name ?? "Account"
            let windowName = key == RateLimitWindowName.fiveHour ? "5-hour"
                : key == RateLimitWindowName.sevenDay ? "7-day"
                : PacerSettings.MenuBarChipItem.scopedDisplayName(fromIdentity: key)
            return ChipRowInfo(
                symbol: "person.2", title: "\(name) · \(windowName) %",
                subtitle: "Always this account, whichever one is signed in",
                isDormant: false)
        case .scoped(let identity):
            if let window = windows.first(where: { $0.key == identity }) {
                let pct = window.usedPercentage.map { " · \(SafeInt.value($0, rounding: .toNearestOrAwayFromZero))% used" } ?? ""
                return ChipRowInfo(
                    symbol: Self.scopedChipSymbol, title: "\(window.displayName) %",
                    subtitle: "Scoped window\(pct)", isDormant: false)
            }
            let name = PacerSettings.MenuBarChipItem.scopedDisplayName(fromIdentity: identity)
            return ChipRowInfo(
                symbol: Self.scopedChipSymbol, title: "\(name) %",
                subtitle: "Paused — not in current usage", isDormant: true)
        }
    }

    /// Picker label for a driver option — the window's name plus its live
    /// utilization when known, so the user can tell "Fable · 49%" apart from
    /// "Opus · 84%" at a glance.
    private func driverOptionLabel(_ window: MenuBarWindowItem) -> String {
        guard let pct = window.usedPercentage else { return window.displayName }
        return "\(window.displayName) · \(SafeInt.value(pct, rounding: .toNearestOrAwayFromZero))%"
    }

    var body: some View {
        PacerCard("Menu bar", content: {
            VStack(alignment: .leading, spacing: 14) {
                enabledList
                if hasAddableChips {
                    addList
                }
                Divider().opacity(0.4)
                LabeledControlRow(label: "Icon style") {
                    Picker("Icon style", selection: styleSelection) {
                        ForEach(PacerSettings.MenuBarIconStyle.allCases) { style in
                            Text(style.label).tag(style.rawValue)
                        }
                    }
                    .labelsHidden()
                    .disabled(!iconIsEnabled)
                }
                // Single-glyph styles (gauge / ring-fill / dot) are painted by
                // one window's usage — the "driver". The activity-rings style
                // draws its own configurable ring set, so swap the driver picker
                // for the ring picker when that style is chosen.
                if iconStyle == .activityRings {
                    ringWindowPicker
                } else {
                    LabeledControlRow(label: "Icon driver") {
                        Picker("Icon driver", selection: driverSelection) {
                            ForEach(windows) { window in
                                Text(driverOptionLabel(window)).tag(window.key)
                            }
                            // A previously-chosen window that's no longer
                            // reported: keep the row so the selection stays
                            // visible and the fallback reads clearly.
                            if !MenuBarWindows.driverIsResolvable(key: driverSelection.wrappedValue, windows: windows) {
                                Text("Unavailable — using \(MenuBarWindows.resolveDriver(key: MenuBarWindows.autoDriverKey, windows: windows)?.displayName ?? "5-hour")")
                                    .tag(driverSelection.wrappedValue)
                            }
                        }
                        .labelsHidden()
                        .disabled(!iconIsEnabled)
                    }
                    if showsDriverFallbackNote {
                        Text("The menu-bar icon reflects this window's usage. If it stops being reported, the icon falls back to the 5-hour window, or the 7-day one on a plan without a 5-hour limit.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                TroubleLine(text: edits.trouble(of: SettingName.menuBar.word))
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 6) {
                Text("Drag rows to reorder. Toggle every row off to hide the menu-bar item entirely — Pacer keeps counting.")
                if enabledOrder.isEmpty {
                    Text("Menu-bar item is hidden. Open Pacer from Spotlight or the Dock when you want the dashboard.")
                        .foregroundStyle(.secondary)
                        .padding(.top, 2)
                }
            }
        })
        .disabled(read.value == nil)
        .reads($read, on: [.settings], for: 0, atMostEvery: .seconds(2)) { daemon, _ in try await daemon.settings() }
        // What can be chosen, with how full it is in whole percent: a list to pick from.
        .reads($choices, on: [.limits, .accounts], for: 0, atMostEvery: .seconds(10)) { daemon, _ in
            try await MenuBarChoices(daemon)
        }
    }

    private var enabledList: some View {
        VStack(alignment: .leading, spacing: 6) {
            if enabledOrder.isEmpty {
                Text("No chips selected — menu-bar item hidden.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 6)
            } else {
                ForEach(enabledOrder) { item in
                    EnabledChipRow(
                        info: rowInfo(for: item),
                        onRemove: { remove(item) },
                        onMoveUp: index(of: item).flatMap { idx in
                            idx == 0 ? nil : { move(from: idx, to: idx - 1) }
                        },
                        onMoveDown: index(of: item).flatMap { idx in
                            idx == enabledOrder.count - 1 ? nil : { move(from: idx, to: idx + 1) }
                        }
                    )
                }
                // `.onMove` would need a `List` parent for drag — we
                // ship arrow buttons + a hint in the footer so the
                // affordance works inside this `VStack`-based card
                // without changing the surrounding chrome.
            }
        }
    }

    private var addList: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Add")
                .font(.caption)
                .foregroundStyle(.secondary)
                .padding(.top, 4)
            // Built-in chips first, then the live scoped per-model windows
            // ("Fable %", "Haiku %", …) so the Add list is fully dynamic.
            ForEach(addableFixedChips) { chip in
                let item = PacerSettings.MenuBarChipItem.fixed(chip)
                AddChipRow(info: rowInfo(for: item)) { add(item) }
            }
            ForEach(addableScopedWindows) { window in
                let item = PacerSettings.MenuBarChipItem.scoped(identity: window.key)
                AddChipRow(info: rowInfo(for: item)) { add(item) }
            }
            // Account-pinned chips, offered only when there is more than one
            // account — with a single login they would say the same thing as
            // the plain 5h/7d chips, at twice the width.
            ForEach(addableAccountChips, id: \.id) { item in
                AddChipRow(info: rowInfo(for: item)) { add(item) }
            }
        }
    }

    // MARK: - Mutation

    /// Changes the look, and the engine's setting with it: what else it says stays.
    private func write(_ change: (inout MenuBarLabelSettings.Values) -> Void) {
        guard let settings = read.value else { return }
        var now = look
        change(&now)
        edits.set(.menuBar, to: MenuBarSetting.value(now, keeping: edits.value(.menuBar, in: settings)))
    }

    private func persist(_ chips: [PacerSettings.MenuBarChipItem]) {
        var seen = Set<String>()
        let unique = chips.filter { seen.insert($0.id).inserted }
        write { $0.chips = PacerSettings.MenuBarChipItem.serializeList(unique) }
    }

    private func index(of item: PacerSettings.MenuBarChipItem) -> Int? {
        enabledOrder.firstIndex(of: item)
    }

    private func add(_ item: PacerSettings.MenuBarChipItem) {
        guard !enabledOrder.contains(item) else { return }
        persist(enabledOrder + [item])
    }

    private func remove(_ item: PacerSettings.MenuBarChipItem) {
        persist(enabledOrder.filter { $0 != item })
    }

    private func move(from: Int, to: Int) {
        var chips = enabledOrder
        guard chips.indices.contains(from),
              (0...chips.count).contains(to),
              from != to else { return }
        let chip = chips.remove(at: from)
        let clamped = max(0, min(chips.count, to))
        chips.insert(chip, at: clamped)
        persist(chips)
    }

    // MARK: - Activity-ring window picker

    /// Shown in place of the driver picker when the icon style is Activity
    /// rings: pick up to 3 windows (5h / 7d / any scoped), ordered outer →
    /// inner. Reuses the same live window enumeration the driver picker offers.
    @ViewBuilder private var ringWindowPicker: some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledControlRow(label: "Rings") {
                Text("Outer → inner, up to 3")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
            ForEach(Array(ringOrder.enumerated()), id: \.element) { idx, key in
                ringRow(key: key, index: idx)
            }
            if !addableRingWindows.isEmpty {
                Text("Add")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 4)
                ForEach(addableRingWindows) { window in
                    AddRingRow(label: driverOptionLabel(window)) { addRing(window.key) }
                }
            }
            Text("Each ring shows one window's usage, colored by its band. The default is 5-hour + 7-day.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .padding(.top, 2)
        }
        .disabled(!iconIsEnabled)
    }

    @ViewBuilder
    private func ringRow(key: String, index: Int) -> some View {
        let window = windows.first(where: { $0.key == key })
        RingWindowRow(
            label: window.map(driverOptionLabel) ?? MenuBarWindows.name(ofMissing: key),
            ringIndex: index + 1,
            isUnavailable: window == nil,
            onRemove: ringOrder.count > 1 ? { removeRing(key) } : nil,
            onMoveUp: index == 0 ? nil : { moveRing(from: index, to: index - 1) },
            onMoveDown: index == ringOrder.count - 1 ? nil : { moveRing(from: index, to: index + 1) }
        )
    }

    private func persistRings(_ keys: [String]) {
        write { $0.ringWindows = Self.rings(keys).joined(separator: ",") }
    }

    /// Deduped (in their order), without empties, at most `maxRingWindows`.
    private static func rings(_ keys: [String]) -> [String] {
        var seen = Set<String>()
        var out: [String] = []
        for key in keys where !key.isEmpty && seen.insert(key).inserted {
            out.append(key)
            if out.count == MenuBarWindows.maxRingWindows { break }
        }
        return out
    }

    private func addRing(_ key: String) {
        guard ringOrder.count < MenuBarWindows.maxRingWindows,
              !ringOrder.contains(key) else { return }
        persistRings(ringOrder + [key])
    }

    private func removeRing(_ key: String) {
        // Never remove the last ring — the icon must draw at least one.
        guard ringOrder.count > 1 else { return }
        persistRings(ringOrder.filter { $0 != key })
    }

    private func moveRing(from: Int, to: Int) {
        var keys = ringOrder
        guard keys.indices.contains(from),
              (0..<keys.count).contains(to),
              from != to else { return }
        let key = keys.remove(at: from)
        keys.insert(key, at: to)
        persistRings(keys)
    }
}

/// Resolved display data for a menu-bar chip row — the same shape for a fixed
