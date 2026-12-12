import SwiftUI
import SwiftData
import PacerCore
import PacerUI

/// Pacer's preferences UI. Embedded as the 5th destination in the main
/// window's sidebar (`Cmd+5`) and reachable via `Cmd+,` and the menu-
/// bar popover. All values bind to the App Group `UserDefaults` (via
/// `PacerSettings`) so the menu bar, in-process scan, and widgets pick
/// up changes without a restart.
///
/// Layout: scrolling stack grouped into three sections — General,
/// Notifications, Data — each introduced by a tracked uppercase label
/// (matching the sidebar's section style) above a column of
/// `PacerCard` surfaces. Earlier attempts used (a) an inner-sidebar
/// "tabs in tabs" pattern that mimicked macOS Sequoia System Settings
/// — overkill for a settings surface this small — and (b) `Form {
/// Section }.formStyle(.grouped)`, which on macOS Sequoia in dark mode
/// produced almost no visible row grouping and read as a flat list of
/// stuff with no chrome. PacerCard gives the same surface language as
/// the dashboard, so Settings reads as a continuation of the app
/// rather than its own visual idiom.
struct SettingsView: View {
    /// The switcher-logins card's status, loaded here rather than by the card:
    /// the card is absent until there is something to show, and a `.task` on
    /// an absent view never runs (AGENTS.md trap list), so the card could never
    /// have loaded its own status.
    @State private var switcherStatus: ParkedCredentialStore.SwitcherStatus?
    @AppStorage(PacerSettings.Key.switcherCredentialsEnabled, store: PacerSettings.store)
    private var switcherEnabled: Bool = true

    var body: some View {
        // Read here, not inside a section's stored closure, so a login switch
        // redraws this view and the `.id` below rebuilds the alerts card
        // against the new account (#140; AGENTS.md, "SwiftUI state and data
        // flow").
        let activeAccountId = UsageScope.shared.activeAccountId
        let switcherStatus = self.switcherStatus
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                SettingsSection("General") {
                    StartupCard()
                    MenuBarCard()
                }
                SettingsSection("Notifications") {
                    RateLimitAlertsCard(activeAccountId: activeAccountId)
                        .id(activeAccountId)
                    BurnRateAlertCard()
                    DailyCostAlertCard()
                    ResetAlertCard()
                    CustomRulesCard()
                    DailySummaryCard()
                    NotificationTestCard()
                }
                SettingsSection("Authentication") {
                    TokensCard()
                    DesktopCredentialsCard()
                    if let switcherStatus, switcherStatus.saved > 0 {
                        SwitcherCredentialsCard(status: switcherStatus, enabled: $switcherEnabled)
                    }
                }
                SettingsSection("Data") {
                    CostCalculationCard()
                    ProjectAliasesPointerCard()
                    StorageCard()
                    DatabaseCard()
                    LogsCard()
                }
                SettingsSection("Integrations") {
                    APIServerCard()
                    ClaudeSkillCard()
                    CommandLineCard()
                }
                SettingsSection("Privacy") {
                    TelemetryCard()
                }
            }
            .padding(.horizontal, 24)
            .padding(.top, 18)
            .padding(.bottom, 28)
            // Cap inner width so wide windows don't stretch the
            // cards across the entire detail pane; left-aligned so
            // the cards sit consistently flush with the sidebar.
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .topLeading)
        }
        // Click anywhere off a text field to dismiss its focus ring.
        #if canImport(AppKit)
        .modifier(DismissFocusOnOutsideClick())
        #endif
        .task {
            await loadSwitcherStatus()
            // The first discovery after launch may not have run yet; look
            // again once it has, so "live" reflects what the poller found.
            try? await Task.sleep(for: .seconds(5))
            await loadSwitcherStatus()
        }
        .onChange(of: switcherEnabled) { _, _ in
            // A toggle is the user asking to try now, failure or not.
            Task {
                // `resetFailures()` takes only the store's state lock, which
                // is never held across a discovery's keychain listing or its
                // `security` runs, so it returns at once. Detached all the
                // same: main takes no lock it does not have to.
                await Task.detached(priority: .userInitiated) {
                    ParkedCredentialStore.shared.resetFailures()
                }.value
                await TokenPoolStatus.shared.rediscoverTokens()
                await loadSwitcherStatus()
            }
        }
    }

    /// Off the main actor: the listing walks every generic-password item.
    private func loadSwitcherStatus() async {
        switcherStatus = await RenderReadiness.task("settings", priority: .utility) {
            ParkedCredentialStore.shared.switcherStatus()
        }.value
    }
}

// MARK: - Section header

/// Tracked uppercase label above a group of related cards. Mirrors the
/// sidebar's `SidebarSection` style at a slightly larger 12pt so it
/// reads cleanly across the wider detail pane while still sitting
/// quieter than the card titles below it.
private struct SettingsSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    init(_ title: String, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: PacerDesign.sectionSpacing) {
            Text(title.uppercased())
                .font(.system(size: 12, weight: .semibold))
                .tracking(0.6)
                .foregroundStyle(.secondary)
                .padding(.leading, 4)
                .padding(.bottom, -4)
            content()
        }
    }
}

// MARK: - Startup

private struct StartupCard: View {
    @State private var loginItemStatus: LoginItemController.Status = .unknown
    @State private var actionError: String?

    /// On for `.requiresApproval` too: that is registered and waiting on the
    /// user, which the warning below says. Reading it as off hid the choice.
    /// Flipping it records the choice, which launch re-applies if macOS drops
    /// the registration (`LoginItemController.reconcileAtLaunch`).
    private var isEnabled: Binding<Bool> {
        Binding(
            get: { LoginItemController.isOn(loginItemStatus) },
            set: { newValue in
                actionError = nil
                Task { @MainActor in
                    do {
                        try await LoginItemController.setEnabled(newValue)
                        // Not a defaults key, so the settings watch cannot see it.
                        Analytics.capture(.settingChanged(key: "open_at_login", value: newValue ? "true" : "false"))
                    } catch {
                        actionError = newValue
                            ? "Could not register: \(error.localizedDescription)"
                            : "Could not unregister: \(error.localizedDescription)"
                    }
                    refresh()
                }
            }
        )
    }

    var body: some View {
        PacerCard("Startup", content: {
            VStack(alignment: .leading, spacing: 10) {
                Toggle("Open Pacer at login", isOn: isEnabled)
                if loginItemStatus == .requiresApproval {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.orange)
                        Text("Approval required.")
                            .font(.caption)
                        Button("Open System Settings") {
                            LoginItemController.openSystemSettingsApproval()
                        }
                        .pacerDenseControl()
                    }
                }
                if let err = actionError {
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
        }, footer: {
            Text("When enabled, Pacer launches at login and runs in the background — no window opens unless you open it explicitly. Data collection (JSONL scan + OAuth poll) starts automatically and continues even when no window is visible.")
        })
        .onAppear { refresh() }
        // The approval this card asks for happens in System Settings, and a
        // login item can be removed there too. Re-read on the way back, or
        // "Approval required." stayed up after the user approved.
        .onReceive(NotificationCenter.default.publisher(
            for: NSApplication.didBecomeActiveNotification)) { _ in refresh() }
    }

    /// Off the main thread: the status is an XPC call to smd that can take
    /// seconds (Sentry PACER-N), and this also runs every time Pacer comes
    /// to the front with Settings open, not only on a click.
    private func refresh() {
        Task { @MainActor in
            loginItemStatus = await LoginItemController.statusOffMain()
        }
    }
}

// MARK: - Menu Bar

/// Lets the user pick any combination of menu-bar chips (icon, 5h%,
/// 7d%, today cost, today tokens, active model) and reorder them via
/// drag. Persists through `PacerSettings.setMenuBarChips`, which the
/// live `MenuBarLabel` reads via @AppStorage so changes apply in real
/// time without a relaunch.
///
/// Why a chip list rather than a fixed-style picker: the previous
/// 4-way enum (icon / percent / icon+percent / hidden) couldn't surface
/// today's cost, the 7-day window, or the active model. The chip list
/// scales to future additions and lets users build the exact at-a-
/// glance summary they want.
// Internal (not private) so the screenshot harness can render this card in
// isolation for the menu-bar-polish mockups.
struct MenuBarCard: View {
    @AppStorage(PacerSettings.Key.menuBarChips, store: PacerSettings.store)
    private var chipsRaw: String = "icon,five_hour_pct"

    @AppStorage(PacerSettings.Key.menuBarIconStyle, store: PacerSettings.store)
    private var iconRaw: String = PacerSettings.MenuBarIconStyle.gaugeNeedle.rawValue

    /// Which window's utilization drives the single-glyph icon. Chosen
    /// explicitly; default is the 5-hour window. A legacy "" still resolves to
    /// 5-hour. See `MenuBarWindows.resolveDriver`.
    @AppStorage(PacerSettings.Key.menuBarIconDriver, store: PacerSettings.store)
    private var iconDriverRaw: String = MenuBarWindows.defaultDriverKey

    /// The activity-rings window set (outer → inner). Mirrored into `ringOrder`
    /// for editing; the CSV is the source of truth.
    @AppStorage(PacerSettings.Key.menuBarRingWindows, store: PacerSettings.store)
    private var ringWindowsRaw: String = "five_hour,seven_day"

    /// Recent samples so the driver picker can offer the live window set —
    /// 5h / 7d plus every scoped per-model window currently reported.
    /// The **active** login's windows, not the dashboard's scope. This picker
    /// configures what the menu bar draws; which windows exist is a property
    /// of the login you are signed in as, and a settings screen that reshuffled
    /// itself because a chart elsewhere was filtered would be a surprise.
    ///
    /// Loaded once on appear rather than through `@Query`, for the reason
    /// `MenuBarWindowSource.load` documents: an account-predicated `@Query`
    /// re-fetches on every store change, and Pacer's store changes constantly.
    @State private var rateSamples: [LimitSamplePoint] = []
    @State private var scopedSamples: [ScopedWindowRow] = []
    @Environment(\.modelContext) private var modelContext

    /// Every account, for the account-pinned chips: read off the main actor
    /// on `AccountList.dashboardGeneration` (`SettingsReadKey`, #577), not
    /// through a `@Query` that re-ran this card on every save of the store.
    @State private var menuBarAccounts: [SettingsAccount] = []

    private var windows: [MenuBarWindowItem] {
        MenuBarWindowSource.items(
            fiveHour: rateSamples.first { $0.window == RateLimitWindowName.fiveHour },
            sevenDay: rateSamples.first { $0.window == RateLimitWindowName.sevenDay },
            scoped: scopedSamples)
    }

    private func loadWindows() {
        let loaded = MenuBarWindowSource.load(
            modelContext, account: UsageScope.storedActiveAccountId)
        rateSamples = loaded.fixed
        scopedSamples = loaded.scoped
    }

    /// Local mutable mirror of the persisted chip order (fixed + scoped). We
    /// re-derive from the @AppStorage on every read and write back via
    /// `PacerSettings.setMenuBarChipItems`. The local array is what the reorder
    /// controls mutate — binding directly to `chipsRaw` would force CSV
    /// re-parsing on every edit.
    @State private var enabledOrder: [PacerSettings.MenuBarChipItem] = []

    /// Local mutable mirror of the persisted ring-window keys (outer → inner),
    /// edited by the ring picker and written back via
    /// `PacerSettings.setMenuBarRingWindowKeys`.
    @State private var ringOrder: [String] = []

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

    /// Driver-picker selection. Maps a legacy stored "" (old "Auto") onto the
    /// explicit 5-hour key so the picker shows a real row (there is no "Auto"
    /// row anymore); writing back stores the chosen window key.
    private var driverSelection: Binding<String> {
        Binding(
            get: { iconDriverRaw.isEmpty ? MenuBarWindows.defaultDriverKey : iconDriverRaw },
            set: { iconDriverRaw = $0 }
        )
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
    /// The menu bar is the tightest surface in the app, and with several
    /// accounts there is no honest combined number — two 5-hour windows are two
    /// caps on two clocks, not one figure. So rather than Pacer guessing which
    /// account belongs up there, this lets the user say, one window at a time.
    private var addableAccountChips: [PacerSettings.MenuBarChipItem] {
        guard menuBarAccounts.count > 1 else { return [] }
        let enabled = Set(enabledOrder)
        return menuBarAccounts
            .sorted(by: Account.listOrder)
            .flatMap { account in
                // No 5-hour chip for an account without a 5-hour window: it
                // would read blank forever.
                (account.hasNoFiveHourWindow
                    ? [RateLimitWindowName.sevenDay]
                    : [RateLimitWindowName.fiveHour, RateLimitWindowName.sevenDay]).map {
                    PacerSettings.MenuBarChipItem.account(accountId: account.id, window: $0)
                }
            }
            .filter { !enabled.contains($0) }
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
            let name = menuBarAccounts.first { $0.id == accountId }?.shortLabel ?? "Account"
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
        // Read here, so an account write re-runs this body and its read.
        let accountsKey = SettingsReadKey(parts: .accounts)
        PacerCard("Menu bar", content: {
            VStack(alignment: .leading, spacing: 14) {
                enabledList
                if hasAddableChips {
                    addList
                }
                Divider().opacity(0.4)
                LabeledControlRow(label: "Icon style") {
                    Picker("Icon style", selection: $iconRaw) {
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
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 6) {
                Text("Drag rows to reorder. Toggle every row off to hide the menu-bar item entirely — Pacer keeps collecting in the background as long as the app process is running.")
                if enabledOrder.isEmpty {
                    Text("Menu-bar item is hidden. Open Pacer from Spotlight or the Dock when you want the dashboard.")
                        .foregroundStyle(.secondary)
                        .padding(.top, 2)
                }
            }
        })
        .onAppear { reload(); loadWindows() }
        .settingsRead(accountsKey) { read in
            if read.accounts != menuBarAccounts { menuBarAccounts = read.accounts }
        }
        .onReceive(ViewRefreshGate.shared.scanCycles) { _ in
            loadWindows()
        }
        // Which login's windows these are is an input like the data is. A
        // switch posts no scan, so the picker kept the old login's windows
        // until the next poll landed.
        .onChange(of: UsageScope.shared.activeAccountId) { _, _ in loadWindows() }
        // This card is the only writer of the label's four settings: it tells
        // the label once each write has landed, rather than leaving it to the
        // store's notification, which on macOS 15 could start a read that
        // still found the old value (#505).
        .onChange(of: chipsRaw) { _, _ in MenuBarLabelSettings.settingsWritten() }
        .onChange(of: iconRaw) { _, _ in MenuBarLabelSettings.settingsWritten() }
        .onChange(of: iconDriverRaw) { _, _ in MenuBarLabelSettings.settingsWritten() }
        .onChange(of: ringWindowsRaw) { _, _ in MenuBarLabelSettings.settingsWritten() }
        // Keep `enabledOrder` in sync if another surface (CLI, another
        // Settings window) writes to the store while we're open.
        .onAppGroupDefaultsChange(read: {
            (PacerSettings.menuBarChipItems(), PacerSettings.menuBarRingWindowKeys())
        }, apply: { fresh in
            if fresh.0 != enabledOrder {
                enabledOrder = fresh.0
            }
            if fresh.1 != ringOrder {
                ringOrder = fresh.1
            }
        })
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

    private func reload() {
        enabledOrder = PacerSettings.menuBarChipItems()
        ringOrder = PacerSettings.menuBarRingWindowKeys()
    }

    private func persist() {
        PacerSettings.setMenuBarChipItems(enabledOrder)
    }

    private func index(of item: PacerSettings.MenuBarChipItem) -> Int? {
        enabledOrder.firstIndex(of: item)
    }

    private func add(_ item: PacerSettings.MenuBarChipItem) {
        guard !enabledOrder.contains(item) else { return }
        enabledOrder.append(item)
        persist()
    }

    private func remove(_ item: PacerSettings.MenuBarChipItem) {
        enabledOrder.removeAll { $0 == item }
        persist()
    }

    private func move(from: Int, to: Int) {
        guard enabledOrder.indices.contains(from),
              (0...enabledOrder.count).contains(to),
              from != to else { return }
        let chip = enabledOrder.remove(at: from)
        let clamped = max(0, min(enabledOrder.count, to))
        enabledOrder.insert(chip, at: clamped)
        persist()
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
            label: window.map(driverOptionLabel) ?? key,
            ringIndex: index + 1,
            isUnavailable: window == nil,
            onRemove: ringOrder.count > 1 ? { removeRing(key) } : nil,
            onMoveUp: index == 0 ? nil : { moveRing(from: index, to: index - 1) },
            onMoveDown: index == ringOrder.count - 1 ? nil : { moveRing(from: index, to: index + 1) }
        )
    }

    private func persistRings() {
        PacerSettings.setMenuBarRingWindowKeys(ringOrder)
    }

    private func addRing(_ key: String) {
        guard ringOrder.count < MenuBarWindows.maxRingWindows,
              !ringOrder.contains(key) else { return }
        ringOrder.append(key)
        persistRings()
    }

    private func removeRing(_ key: String) {
        // Never remove the last ring — the icon must draw at least one.
        guard ringOrder.count > 1 else { return }
        ringOrder.removeAll { $0 == key }
        persistRings()
    }

    private func moveRing(from: Int, to: Int) {
        guard ringOrder.indices.contains(from),
              (0..<ringOrder.count).contains(to),
              from != to else { return }
        let key = ringOrder.remove(at: from)
        ringOrder.insert(key, at: to)
        persistRings()
    }
}

/// Resolved display data for a menu-bar chip row — the same shape for a fixed
/// chip and a scoped-window chip, so the row views stay chip-type-agnostic.
private struct ChipRowInfo {
    let symbol: String
    let title: String
    let subtitle: String
    /// True for a configured scoped chip whose window isn't currently reported
    /// — the row dims and its subtitle reads "paused".
    let isDormant: Bool
}

/// One row in the enabled-chip list. Shows the chip's icon glyph,
/// label, blurb, and up/down/remove controls. Hover reveals the
/// reorder buttons; they stay visible-but-dim otherwise so first-time
/// users discover them without hovering.
private struct EnabledChipRow: View {
    let info: ChipRowInfo
    let onRemove: () -> Void
    /// `nil` when this is the first row — disables the "up" arrow.
    let onMoveUp: (() -> Void)?
    /// `nil` when this is the last row — disables the "down" arrow.
    let onMoveDown: (() -> Void)?

    @State private var hovering: Bool = false

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: info.symbol)
                .frame(width: 18)
                .foregroundStyle(info.isDormant ? HierarchicalShapeStyle.tertiary : HierarchicalShapeStyle.secondary)
            VStack(alignment: .leading, spacing: 1) {
                Text(info.title)
                    .font(.callout)
                    .foregroundStyle(info.isDormant ? HierarchicalShapeStyle.secondary : HierarchicalShapeStyle.primary)
                Text(info.subtitle)
                    .font(.caption)
                    .foregroundStyle(info.isDormant ? Color.orange : Color.secondary)
            }
            Spacer()
            HStack(spacing: 4) {
                arrowButton(systemImage: "chevron.up", action: onMoveUp)
                arrowButton(systemImage: "chevron.down", action: onMoveDown)
            }
            .opacity(hovering ? 1.0 : 0.55)
            Button(role: .destructive, action: onRemove) {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove from menu bar")
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }

    @ViewBuilder
    private func arrowButton(
        systemImage: String,
        action: (() -> Void)?
    ) -> some View {
        Button {
            action?()
        } label: {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .buttonStyle(.borderless)
        .disabled(action == nil)
    }
}

/// "Add this chip" row shown below the enabled list. Single-tap to
/// append to the end of the order; the user can then drag it into
/// place with the arrow buttons.
private struct AddChipRow: View {
    let info: ChipRowInfo
    let onAdd: () -> Void
    @State private var hovering: Bool = false

    var body: some View {
        Button(action: onAdd) {
            HStack(spacing: 10) {
                Image(systemName: info.symbol)
                    .frame(width: 18)
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 1) {
                    Text(info.title)
                        .font(.callout)
                    Text(info.subtitle)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Image(systemName: "plus.circle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.tint)
            }
            .padding(.vertical, 4)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// One selected activity-ring window. Shows the ring's position (1 = outer),
/// its window label + live %, an "unavailable" flag if the window has vanished,
/// and up/down/remove controls. The remove button is nil for the last ring (the
/// icon must always draw at least one).
private struct RingWindowRow: View {
    let label: String
    let ringIndex: Int
    let isUnavailable: Bool
    let onRemove: (() -> Void)?
    let onMoveUp: (() -> Void)?
    let onMoveDown: (() -> Void)?

    @State private var hovering: Bool = false

    var body: some View {
        HStack(spacing: 10) {
            // A concentric-rings glyph anchors the row; the number reads out
            // this ring's outer→inner position.
            Image(systemName: "circle.circle")
                .frame(width: 18)
                .foregroundStyle(.secondary)
            Text("Ring \(ringIndex)")
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(width: 44, alignment: .leading)
            Text(label)
                .font(.callout)
                .lineLimit(1)
            if isUnavailable {
                Text("unavailable")
                    .font(.caption2)
                    .foregroundStyle(.orange)
            }
            Spacer()
            HStack(spacing: 4) {
                arrowButton(systemImage: "chevron.up", action: onMoveUp)
                arrowButton(systemImage: "chevron.down", action: onMoveDown)
            }
            .opacity(hovering ? 1.0 : 0.55)
            Button(role: .destructive) { onRemove?() } label: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .disabled(onRemove == nil)
            .help(onRemove == nil ? "At least one ring is required" : "Remove ring")
        }
        .padding(.vertical, 4)
        .padding(.horizontal, 8)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
        )
        .onHover { hovering = $0 }
    }

    @ViewBuilder
    private func arrowButton(systemImage: String, action: (() -> Void)?) -> some View {
        Button { action?() } label: {
            Image(systemName: systemImage)
                .font(.system(size: 10, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .buttonStyle(.borderless)
        .disabled(action == nil)
    }
}

/// "Add this window as a ring" row shown below the selected rings while under
/// the 3-ring cap. Single-tap appends it as the innermost ring.
private struct AddRingRow: View {
    let label: String
    let onAdd: () -> Void
    @State private var hovering: Bool = false

    var body: some View {
        Button(action: onAdd) {
            HStack(spacing: 10) {
                Image(systemName: "circle.circle")
                    .frame(width: 18)
                    .foregroundStyle(.secondary)
                Text(label)
                    .font(.callout)
                    .lineLimit(1)
                Spacer()
                Image(systemName: "plus.circle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(.tint)
            }
            .padding(.vertical, 4)
            .padding(.horizontal, 8)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(hovering ? Color.primary.opacity(0.05) : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

private extension PacerSettings.MenuBarChip {
    /// SF Symbol shown in Settings to give each chip-row a visual
    /// anchor. The same icons appear in the menu bar chip-list dropdown
    /// later if we add one — keep them representative.
    var symbolName: String {
        switch self {
        case .icon:          return "gauge.with.dots.needle.50percent"
        case .fiveHourPct:   return "clock"
        case .sevenDayPct:   return "calendar"
        case .todayCost:     return "dollarsign.circle"
        case .todayTokens:   return "number.square"
        case .activeModel:   return "cpu"
        }
    }
}

// MARK: - Rate-limit alerts

/// Combined rate-limit alerts card: the master enable toggle plus the
/// per-window threshold lists (5-hour, 7-day) live together inside one
/// card with subsection labels, so the parent-child relationship reads
/// as a single concept instead of three loose cards. Persists through
/// `PacerSettings` so the live `NotificationCoordinator` (also reading
/// via `PacerSettings.thresholds(forWindow:)`) sees changes
/// immediately.
struct RateLimitAlertsCard: View {
    @AppStorage(PacerSettings.Key.notificationsEnabled, store: PacerSettings.store)
    private var enabled: Bool = false

    /// What the thresholds judge (#318): `RateLimitAlertSource`.
    @AppStorage(PacerSettings.Key.alertSource, store: PacerSettings.store)
    private var alertSource: String = RateLimitAlertSource.readings.rawValue

    @Environment(\.modelContext) private var context

    /// The accounts, the alert rules and the active login's latest scoped
    /// windows, read off the main actor on gated signals (`SettingsReadKey`,
    /// #577). These were three `@Query`s, the heaviest the login's last 200
    /// `UsageLimitSample` rows, re-run on the main thread after every save of
    /// the store, asleep or not. Read in `body`. A rule the user adds, moves
    /// or removes is applied here as it is saved (`AlertRuleWrites`), so the
    /// control shows it at once; the read that follows lands behind it.
    @State private var read = SettingsReadData.empty

    /// Two rows on a switcher machine — cheap, and it decides whether the
    /// per-account note below is worth saying at all.
    private var alertAccounts: [SettingsAccount] { read.accounts }
    private var accountCount: Int { alertAccounts.count }
    private var allAccountsLackFiveHour: Bool {
        !alertAccounts.isEmpty && alertAccounts.allSatisfy(\.hasNoFiveHourWindow)
    }

    /// All alert rules — filtered to this card's `rateLimitPct` scoped rules,
    /// which back the per-window threshold lists and let a window that's gone
    /// missing surface as dormant (rules kept, not deleted).
    private var alertRules: [AlertRuleValue] { read.rules }

    /// The **active** login's scoped windows. Alerts evaluate against the
    /// active account and never against the window's scope — an alarm a
    /// display filter could silence is a footgun — so the card that configures
    /// them lists the same account's windows the evaluator will see.
    ///
    /// The account is an input rather than read from defaults here: a card
    /// that read it for itself kept the previous login's windows after a
    /// switch (the new login's could not be configured, and live rules showed
    /// as paused) until Settings was left and reopened. `SettingsView` keys
    /// the card on it, so a switch builds a new card that reads the new
    /// login's windows for its first frame.
    private let activeAccountId: String?

    init(activeAccountId: String?) {
        self.activeAccountId = activeAccountId
    }

    /// The per-model windows present in the latest poll, active-first then
    /// hottest (the dashboard's `latestBatch` order), excluding the account-wide
    /// rows the fixed 5h/7d subsections already own (`SettingsRead.scopedWindows`).
    private var presentScoped: [ScopedWindowRow] { read.scopedWindows }

    /// Configured scoped windows that aren't in the current poll — their rules
    /// are dormant (kept). Listed after the live windows, marked inactive.
    private var dormantIdentities: [String] {
        alertRules.dormantScopedIdentities(present: Set(presentScoped.map(\.identity))).sorted()
    }

    /// Best display name for a dormant identity — the name stored on its rule
    /// (set to the window label when it was live), falling back to the identity.
    private func dormantTitle(_ identity: String) -> String {
        alertRules.first { $0.isScopedThreshold(for: identity) }?.name ?? identity
    }

    /// The scoped thresholds' writes, each shown at once (`AlertRuleWrites`).
    private var edits: ScopedThresholdEdits {
        ScopedThresholdEdits(
            add: { rule in
                let saved = AlertRuleWrites.insert(rule, in: context)
                read.rules.append(saved)
            },
            set: { id, value in
                // The slider calls this on every drag event, and most land on
                // the whole percent already shown: nothing to write. Each write
                // saves, signals and starts both alert cards' reads again.
                guard let index = read.rules.firstIndex(where: { $0.id == id }),
                      read.rules[index].thresholdValue != value,
                      let saved = AlertRuleWrites.update(id, in: context, { $0.thresholdValue = value })
                else { return }
                read.rules[index] = saved
            },
            remove: { id in
                AlertRuleWrites.delete(id, in: context)
                read.rules.removeAll { $0.id == id }
            })
    }

    var body: some View {
        // Read here: an account write, a poll's rate-limit rows or a rule
        // save re-runs this body and its read.
        let key = SettingsReadKey(parts: [.accounts, .rules, .scopedWindows], account: activeAccountId)
        let edits = self.edits
        PacerCard("Rate-limit alerts", content: {
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable rate-limit notifications", isOn: $enabled)
                    .onChange(of: enabled) { _, newValue in
                        if newValue {
                            Task {
                                await NotificationCoordinator.shared
                                    .requestAuthorizationIfNeeded()
                            }
                        }
                    }
                Picker("Alert from", selection: $alertSource) {
                    Text("Anthropic's readings").tag(RateLimitAlertSource.readings.rawValue)
                    Text("Readings and live estimates").tag(RateLimitAlertSource.readingsAndEstimates.rawValue)
                }
                .disabled(!enabled)
                Divider().opacity(0.4)
                // Hidden only when every tracked account lacks a 5-hour window
                // (all Ultra); with any other account its alerts still apply.
                if !allAccountsLackFiveHour {
                    ThresholdSubsection(title: "5-hour window", window: "five_hour", enabled: enabled)
                    Divider().opacity(0.4)
                }
                ThresholdSubsection(title: "7-day window", window: "seven_day", enabled: enabled)

                // Scoped per-model windows — auto-listed from the latest poll,
                // each defaulting to no alert. Same threshold UI as 5h/7d.
                ForEach(presentScoped, id: \.identity) { row in
                    Divider().opacity(0.4)
                    ScopedThresholdSubsection(
                        identity: row.identity,
                        title: row.label,
                        isActive: row.isActive,
                        isPresent: true,
                        enabled: enabled,
                        rules: alertRules,
                        edits: edits
                    )
                }
                // Dormant windows: configured but absent from the current poll.
                ForEach(dormantIdentities, id: \.self) { identity in
                    Divider().opacity(0.4)
                    ScopedThresholdSubsection(
                        identity: identity,
                        title: dormantTitle(identity),
                        isActive: false,
                        isPresent: false,
                        enabled: enabled,
                        rules: alertRules,
                        edits: edits
                    )
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 8) {
                Text("Pacer fires a banner each time usage crosses a threshold upward (e.g. 50%, 75%, 90% in one cycle). Each banner fires at most once per cycle. The first banner triggers the system permission prompt.")
                Text("With live estimates, a banner can come up to one reading earlier and says it is an estimate. Reset banners always wait for a reading.")
                Text("Per-model windows (e.g. a weekly Fable cap) appear automatically when your account reports them, and start with no alert. A window that stops being reported keeps its alerts but pauses until it returns.")
                // Only with more than one account: on a single-account machine
                // this is a distinction without a difference, and the card is
                // already long.
                //
                // It earns the line because the behaviour is otherwise
                // invisible. These thresholds are watched on *every* account,
                // including the one you are not signed into — which is the
                // whole point, since that account can still be filling up — and
                // there is nothing on screen that would tell you.
                if accountCount > 1 {
                    Text("These thresholds apply to every account, including the one you're not signed into. Banners say which account they're about.")
                }
                HStack(spacing: 8) {
                    Text("Not seeing banners?")
                    Button("Open System Settings → Notifications") {
                        openNotificationsSettings()
                    }
                    .pacerDenseControl()
                }
                Text("Pacer's banner style is set there — choose **Banners** or **Alerts** rather than **None**.")
            }
        })
        .settingsRead(key) { fresh in
            if fresh != read { read = fresh }
        }
    }

    private func openNotificationsSettings() {
        // Apple-documented preferences URL scheme; both literals are
        // guaranteed to parse, so the force-unwraps cannot fail.
        let direct = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")!
        if NSWorkspace.shared.open(direct) {
            return
        }
        let root = URL(string: "x-apple.systempreferences:")!
        NSWorkspace.shared.open(root)
    }
}

/// One window's threshold list rendered inline inside the combined
/// rate-limit card — small uppercase label on top with an "Add" button
/// trailing, followed by per-threshold slider rows.
private struct ThresholdSubsection: View {
    let title: String
    let window: String
    let enabled: Bool

    @State private var thresholds: [Int] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline) {
                Eyebrow(text: title)
                Spacer()
                Button {
                    addThreshold()
                } label: {
                    Label("Add threshold", systemImage: "plus.circle.fill")
                        .labelStyle(.titleAndIcon)
                }
                .pacerDenseControl()
                .disabled(!enabled)
            }
            if thresholds.isEmpty {
                Text("No thresholds — Pacer won't notify for this window.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 2)
            } else {
                ForEach(Array(thresholds.enumerated()), id: \.offset) { idx, _ in
                    ThresholdRow(
                        value: thresholdBinding(for: idx),
                        enabled: enabled,
                        onRemove: { remove(at: idx) }
                    )
                }
            }
        }
        .onAppear { reload() }
        // Re-pull when the App Group store changes so two Settings
        // panels (or a CLI write) stay in sync.
        .onAppGroupDefaultsChange(read: { [window = self.window] in
            PacerSettings.thresholds(forWindow: window)
        }, apply: { fresh in
            if fresh != thresholds {
                thresholds = fresh
            }
        })
    }

    private func reload() {
        thresholds = PacerSettings.thresholds(forWindow: window)
    }

    private func persist() {
        PacerSettings.setThresholds(thresholds, forWindow: window)
        thresholds = PacerSettings.thresholds(forWindow: window)
    }

    private func addThreshold() {
        let defaultValue: Int
        if let highest = thresholds.last {
            defaultValue = min(99, (highest + 99) / 2)
        } else {
            defaultValue = 75
        }
        thresholds.append(defaultValue)
        persist()
    }

    private func remove(at idx: Int) {
        guard thresholds.indices.contains(idx) else { return }
        thresholds.remove(at: idx)
        persist()
    }

    private func thresholdBinding(for idx: Int) -> Binding<Int> {
        Binding(
            get: {
                guard thresholds.indices.contains(idx) else { return 0 }
                return thresholds[idx]
            },
            set: { newValue in
                guard thresholds.indices.contains(idx) else { return }
                thresholds[idx] = max(1, min(99, newValue))
                persist()
            }
        )
    }
}

/// One row in the threshold list. Slider fills the available width;
/// the value is shown to the right alongside a delete button.
private struct ThresholdRow: View {
    @Binding var value: Int
    let enabled: Bool
    let onRemove: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Slider(
                value: Binding(
                    get: { Double(value) },
                    set: { value = SafeInt.value($0, rounding: .toNearestOrAwayFromZero) }
                ),
                in: 1...99
            )
            .pacerDenseControl()
            .disabled(!enabled)
            Text("\(value)%")
                .font(.callout)
                .fontWeight(.semibold)
                .fontDesign(.rounded)
                .monospacedDigit()
                .frame(width: 44, alignment: .trailing)
                .foregroundStyle(enabled ? .primary : .secondary)
            Button(role: .destructive) {
                onRemove()
            } label: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove threshold")
        }
    }
}

/// One scoped per-model window's threshold list, the scoped analogue of
/// `ThresholdSubsection`. Instead of the fixed windows' CSV in `PacerSettings`,
/// each threshold is an `AlertRule` row (`metric == rateLimitPct`,
/// `scopedWindow == identity`) so the rows persist ("kept, not deleted") and a
/// window that disappears from the poll simply shows as dormant.
private struct ScopedThresholdSubsection: View {
    let identity: String
    let title: String
    /// The window currently in effect for the account (server's binding limit).
    let isActive: Bool
    /// Present in the latest poll. `false` ⇒ dormant (alerts kept but paused).
    let isPresent: Bool
    /// Master `notificationsEnabled` — greys the controls when off.
    let enabled: Bool
    /// All alert rules; filtered to this identity's rate-limit rows below.
    let rules: [AlertRuleValue]
    /// The card's writes, which it shows as they are saved.
    let edits: ScopedThresholdEdits

    private var myRules: [AlertRuleValue] {
        rules
            .filter { $0.isScopedThreshold(for: identity) }
            .sorted { $0.thresholdValue < $1.thresholdValue }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Eyebrow(text: title)
                if isActive {
                    Text("in effect")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.tint)
                } else if !isPresent {
                    Text("paused — not in current usage")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.tertiary)
                }
                Spacer()
                Button {
                    addThreshold()
                } label: {
                    Label("Add threshold", systemImage: "plus.circle.fill")
                        .labelStyle(.titleAndIcon)
                }
                .pacerDenseControl()
                .disabled(!enabled)
            }
            if myRules.isEmpty {
                Text(isPresent
                     ? "No alert — Pacer won't notify for this window."
                     : "No alert.")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .padding(.vertical, 2)
            } else {
                ForEach(myRules, id: \.id) { rule in
                    ScopedThresholdRow(
                        rule: rule,
                        enabled: enabled && isPresent,
                        onSet: { edits.set(rule.id, $0) },
                        onRemove: { edits.remove(rule.id) }
                    )
                }
            }
        }
    }

    private func addThreshold() {
        let highest = myRules.map { SafeInt.value($0.thresholdValue, rounding: .toNearestOrAwayFromZero) }.max()
        let defaultValue = highest.map { min(99, ($0 + 99) / 2) } ?? 75
        edits.add(AlertRule(
            name: title,
            metric: AlertRuleMetric.rateLimitPct,
            thresholdValue: Double(defaultValue),
            scopedWindow: identity
        ))
    }
}

/// The Rate-limit alerts card's writes of its scoped thresholds: each saves
/// on the main context (`AlertRuleWrites`) and puts what it saved on screen at
/// once, ahead of the read the save sets off.
private struct ScopedThresholdEdits {
    let add: (AlertRule) -> Void
    /// The rule's id and its new threshold.
    let set: (String, Double) -> Void
    let remove: (String) -> Void
}

/// One scoped-window threshold row — a slider that saves the backing
/// `AlertRule` as it moves, with the value and a delete button trailing.
/// Mirrors `ThresholdRow` but persists via SwiftData rather than the CSV
/// store.
private struct ScopedThresholdRow: View {
    let rule: AlertRuleValue
    let enabled: Bool
    /// Saves the new threshold and shows it (`ScopedThresholdEdits.set`).
    let onSet: (Double) -> Void
    let onRemove: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Slider(
                value: Binding(
                    get: { rule.thresholdValue },
                    set: { onSet(max(1, min(99, $0.rounded()))) }
                ),
                in: 1...99
            )
            .pacerDenseControl()
            .disabled(!enabled)
            Text("\(Int(rule.thresholdValue))%")
                .font(.callout)
                .fontWeight(.semibold)
                .fontDesign(.rounded)
                .monospacedDigit()
                .frame(width: 44, alignment: .trailing)
                .foregroundStyle(enabled ? .primary : .secondary)
            Button(role: .destructive) {
                onRemove()
            } label: {
                Image(systemName: "minus.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.borderless)
            .help("Remove threshold")
        }
    }
}

// MARK: - Daily cost alert

private struct DailyCostAlertCard: View {
    @AppStorage(PacerSettings.Key.notifyOnDailyCost, store: PacerSettings.store)
    private var dailyCostEnabled: Bool = false

    @AppStorage(PacerSettings.Key.dailyCostThresholdUSD, store: PacerSettings.store)
    private var dailyCostThreshold: Double = 50

    /// Always USD — see `DailyAggregate.totalCostUSD`'s denomination
    /// comment. A EUR-locale user typing "50" expects €50 but the
    /// underlying compare against today's-USD-cost still treats it
    /// as $50, so we lock the format code here.
    private let currencyCode: String = "USD"

    var body: some View {
        PacerCard("Daily cost alert") {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Notify when today's cost exceeds threshold", isOn: $dailyCostEnabled)
                LabeledControlRow(label: "Cost threshold") {
                    HStack(spacing: 4) {
                        TextField("Amount", value: $dailyCostThreshold,
                                  format: .currency(code: currencyCode))
                            .multilineTextAlignment(.trailing)
                            .frame(width: 110)
                        Stepper("", value: $dailyCostThreshold, in: 1...10_000, step: 5)
                            .labelsHidden()
                    }
                    .disabled(!dailyCostEnabled)
                }
            }
        }
    }
}

// MARK: - Custom alert rules

private struct CustomRulesCard: View {
    @Environment(\.modelContext) private var context
    /// The alert rules, oldest first, and the accounts, read off the main
    /// actor on gated signals (`SettingsReadKey`, #577), not through two
    /// `@Query`s re-run on the main thread after every save of the store.
    /// Read in `body`. A rule added, toggled or removed here is applied as it
    /// is saved (`AlertRuleWrites`), so the control shows it at once.
    @State private var read = SettingsReadData.empty
    private var rules: [AlertRuleValue] { read.rules }
    @State private var draftMetric: String = AlertRuleMetric.weeklyCost
    @State private var draftName: String = ""
    @State private var draftThreshold: Double = 100
    /// Which account a new rule watches. `nil` = every account, which stays the
    /// default: a spend cap should not narrow itself the day a second login
    /// appears.
    @State private var draftAccount: String?
    /// Shown only when there is more than one — a picker with a single option
    /// is a question with one answer.
    private var accounts: [SettingsAccount] { read.accounts }

    private var isMultiAccount: Bool { accounts.count > 1 }

    private func accountName(_ id: String?) -> String? {
        guard let id, isMultiAccount else { return nil }
        return accounts.first { $0.id == id }?.shortLabel
    }

    var body: some View {
        // Read here: an account write or a rule save re-runs this body and its
        // read.
        let key = SettingsReadKey(parts: [.accounts, .rules])
        PacerCard("Custom alerts", content: {
            VStack(alignment: .leading, spacing: 12) {
                // Scoped rate-limit rules (metric == rateLimitPct) are owned by
                // the auto-listed Rate-limit alerts card above — exclude them
                // here so they don't read as broken custom rules.
                ForEach(rules.filter { $0.metric != AlertRuleMetric.rateLimitPct }, id: \.id) { rule in
                    RuleRow(rule: rule, accountName: accountName(rule.accountId),
                            onToggle: { setEnabled(rule.id, $0) }) {
                        AlertRuleWrites.delete(rule.id, in: context)
                        read.rules.removeAll { $0.id == rule.id }
                    }
                    Divider().opacity(0.3)
                }
                addRow
            }
        }, footer: {
            Text("Add rules for metrics not covered by the built-in toggles — weekly cost, daily tokens, etc. Each fires at most once per day per rule.")
        })
        .settingsRead(key) { fresh in
            if fresh != read { read = fresh }
        }
    }

    /// Saves the rule's switch and shows it at once. The switch wrote the
    /// model object it was bound to and left the save to the context's
    /// autosave; it saves now, so the read that follows sees it.
    private func setEnabled(_ id: String, _ enabled: Bool) {
        guard let saved = AlertRuleWrites.update(id, in: context, { $0.enabled = enabled }),
              let index = read.rules.firstIndex(where: { $0.id == id }) else { return }
        read.rules[index] = saved
    }

    @ViewBuilder
    private var addRow: some View {
        HStack(spacing: 12) {
            TextField("Name", text: $draftName)
                .textFieldStyle(.roundedBorder)
                .frame(minWidth: 120)
            Picker("", selection: $draftMetric) {
                ForEach(AlertRuleMetric.all, id: \.self) { metric in
                    Text(AlertRuleMetric.label(for: metric)).tag(metric)
                }
            }
            .labelsHidden()
            .frame(width: 180)
            if isMultiAccount {
                Picker("", selection: $draftAccount) {
                    Text("All accounts").tag(String?.none)
                    ForEach(accounts.sorted(by: Account.listOrder), id: \.id) { account in
                        Text(account.shortLabel).tag(String?.some(account.id))
                    }
                }
                .labelsHidden()
                .frame(width: 150)
            }
            thresholdField
            Spacer()
            Button("Add") {
                let trimmed = draftName.trimmingCharacters(in: .whitespaces)
                guard !trimmed.isEmpty, draftThreshold > 0 else { return }
                let saved = AlertRuleWrites.insert(AlertRule(
                    name: trimmed,
                    metric: draftMetric,
                    thresholdValue: draftThreshold,
                    accountId: draftAccount
                ), in: context)
                read.rules.append(saved)
                draftName = ""
                draftThreshold = 100
            }
            .buttonStyle(.borderedProminent)
            .disabled(draftName.trimmingCharacters(in: .whitespaces).isEmpty || draftThreshold <= 0)
        }
    }

    @ViewBuilder
    private var thresholdField: some View {
        if AlertRuleMetric.isCurrency(draftMetric) {
            HStack(spacing: 2) {
                Text("$").foregroundStyle(.secondary)
                TextField("Threshold", value: $draftThreshold, format: .number)
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.trailing)
                    .frame(width: 80)
            }
        } else {
            TextField("Threshold", value: $draftThreshold, format: .number)
                .textFieldStyle(.roundedBorder)
                .multilineTextAlignment(.trailing)
                .frame(width: 100)
        }
    }

    private struct RuleRow: View {
        let rule: AlertRuleValue
        /// Nil on a single-account machine, or for a rule that watches every
        /// account — in both cases there is nothing worth saying.
        let accountName: String?
        /// Saves the switch and shows it (`CustomRulesCard.setEnabled`).
        let onToggle: (Bool) -> Void
        let onRemove: () -> Void

        var body: some View {
            HStack(spacing: 12) {
                Toggle("", isOn: Binding(get: { rule.enabled }, set: { onToggle($0) }))
                    .labelsHidden()
                VStack(alignment: .leading, spacing: 2) {
                    Text(rule.name)
                        .font(.system(size: 13, weight: .medium))
                    Text(subtitle)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }
                Spacer()
                Button(role: .destructive) {
                    onRemove()
                } label: {
                    Image(systemName: "minus.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.borderless)
                .help("Remove rule")
            }
        }

        private var subtitle: String {
            let base = "\(AlertRuleMetric.label(for: rule.metric)) ≥ \(formatThreshold)"
            guard let accountName else { return base }
            return "\(base) · \(accountName)"
        }

        private var formatThreshold: String {
            if AlertRuleMetric.isCurrency(rule.metric) {
                return pacerCost(rule.thresholdValue)
            } else {
                return pacerTokens(Int64(rule.thresholdValue))
            }
        }
    }
}

// MARK: - Burn-rate warning

private struct BurnRateAlertCard: View {
    @AppStorage(PacerSettings.Key.notifyBurnRate, store: PacerSettings.store)
    private var enabled: Bool = false

    var body: some View {
        PacerCard("Burn-rate warning", content: {
            Toggle("Warn when my usage pace will hit a limit before it resets", isOn: $enabled)
        }, footer: {
            Text("Pacer projects each window forward along your own daily rhythm and warns you ahead of time if you're on track to hit a limit before it resets — with a follow-up only if the situation gets meaningfully worse. Fires only once you're past 50% used. Per-model windows get the same warning wherever you've set a threshold alert for them below — once Pacer has watched that window reset a few times.")
        })
    }
}

// MARK: - Reset notifications

private struct ResetAlertCard: View {
    @AppStorage(PacerSettings.Key.notifyOnReset, store: PacerSettings.store)
    private var resetEnabled: Bool = false

    @AppStorage(PacerSettings.Key.notifyGlobalReset, store: PacerSettings.store)
    private var globalResetEnabled: Bool = true

    var body: some View {
        PacerCard("Reset notifications", content: {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Notify when a rate-limit window resets", isOn: $resetEnabled)
                Toggle("Notify when Anthropic resets limits early", isOn: $globalResetEnabled)
            }
        }, footer: {
            Text("The first fires on a normal rollover — the 5-hour or 7-day window rolling over on schedule (usage drops near zero and the next reset moves forward). The second fires when Anthropic resets everyone's limits ahead of schedule: usage collapses to zero but your reset day doesn't move. Pacer waits for the drop to hold across a few minutes of polling, so a transient blip won't trigger it.")
        })
    }
}

// MARK: - Daily summary

private struct DailySummaryCard: View {
    @AppStorage(PacerSettings.Key.notifyDailySummary, store: PacerSettings.store)
    private var dailySummaryEnabled: Bool = false

    @AppStorage(PacerSettings.Key.dailySummaryHour, store: PacerSettings.store)
    private var dailySummaryHour: Int = 21

    var body: some View {
        PacerCard("Daily summary", content: {
            VStack(alignment: .leading, spacing: 12) {
                Toggle("Send a daily summary banner", isOn: $dailySummaryEnabled)
                LabeledControlRow(label: "Send at") {
                    Picker("Send at", selection: $dailySummaryHour) {
                        ForEach(0..<24, id: \.self) { h in
                            Text(pacerHourLabel(h)).tag(h)
                        }
                    }
                    .labelsHidden()
                    .frame(width: 130)
                    .disabled(!dailySummaryEnabled)
                }
            }
        }, footer: {
            Text("Quiet, informational banner showing today's spend and top model. Fires once per day after the chosen time, only if you've used Claude Code that day.")
        })
    }
}

// MARK: - Notification test

private struct NotificationTestCard: View {
    @State private var testStatus: TestStatus = .idle

    enum TestStatus: Equatable {
        case idle, sending, sent, denied, failed(String)

        static func == (lhs: TestStatus, rhs: TestStatus) -> Bool {
            switch (lhs, rhs) {
            case (.idle, .idle), (.sending, .sending),
                 (.sent, .sent), (.denied, .denied):
                return true
            case (.failed, .failed): return true
            default: return false
            }
        }
    }

    var body: some View {
        PacerCard("Notification test") {
            HStack {
                Button("Send test notification") {
                    Task { await sendTestNotification() }
                }
                .disabled(testStatus == .sending)
                if let label = testLabel {
                    Text(label)
                        .font(.caption)
                        .foregroundStyle(testColor)
                }
                Spacer()
            }
        }
    }

    private var testLabel: String? {
        switch testStatus {
        case .idle:        return nil
        case .sending:     return "sending…"
        case .sent:        return "sent"
        case .denied:      return "system denied; check System Settings → Notifications → Pacer"
        case .failed(let m): return "failed: \(m)"
        }
    }

    private var testColor: Color {
        switch testStatus {
        case .sent:    return .green
        case .denied, .failed: return .orange
        default:       return .secondary
        }
    }

    private func sendTestNotification() async {
        testStatus = .sending
        let outcome = await NotificationCoordinator.shared.sendTestNotification()
        await MainActor.run {
            switch outcome {
            case .delivered:        testStatus = .sent
            case .denied:           testStatus = .denied
            case .failed(let msg):  testStatus = .failed(msg)
            }
        }
    }
}

// MARK: - Cost calculation

private struct CostCalculationCard: View {
    @AppStorage(PacerSettings.Key.costMode, store: PacerSettings.store)
    private var costMode: String = "auto"

    var body: some View {
        PacerCard("Cost calculation", content: {
            Picker("Mode", selection: $costMode) {
                Text("Auto (prefer stored, calculate when missing)").tag("auto")
                Text("Calculate (always from tokens × pricing)").tag("calculate")
                Text("Display (only stored Claude Code costs)").tag("display")
            }
            .pickerStyle(.radioGroup)
            .labelsHidden()
        }, footer: {
            Text("**Auto** matches `bun x ccusage`. **Calculate** is what you want when older Claude Code lines lack `costUSD`. **Display** only shows server-supplied numbers and ignores tokens that didn't come with one.")
        })
    }
}

// MARK: - Project aliases pointer

/// Alias management moved to the Projects tab (page header → "Aliases…").
/// This signpost lives where the alias card used to be (Settings → Data)
/// so anyone who looks here is pointed to the new home, with a one-click
/// jump that switches the sidebar to Projects.
private struct ProjectAliasesPointerCard: View {
    var body: some View {
        PacerCard("Project aliases", content: {
            HStack(spacing: 12) {
                Text("Merge renamed folders, sibling worktrees, and cross-machine paths into one project.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 12)
                Button("Open in Projects") {
                    NotificationCenter.default.post(
                        name: .pacerSelectDestination,
                        object: ContentView.Destination.projects
                    )
                }
                .pacerDenseControl()
            }
        }, footer: {
            Text("Managed from the Projects tab now — pick a time range and open **Aliases…** in the page header.")
        })
    }
}

// MARK: - Authentication

/// Opt-out: read the Claude Code logins an account switcher (cswap) keeps in
/// the keychain, so an account you switched away from keeps a live token after
/// Pacer's own copy expires (#170). `SettingsView` shows it only when there is
/// something to read, and owns the status. Listing cannot prompt, and the
/// store stops reading for the session after any failure, so the status line
/// is where a problem shows.
private struct SwitcherCredentialsCard: View {
    let status: ParkedCredentialStore.SwitcherStatus
    @Binding var enabled: Bool

    var body: some View {
        PacerCard("Account switcher", content: {
            VStack(alignment: .leading, spacing: 10) {
                Toggle("Read cswap's saved logins", isOn: $enabled)
                HStack(spacing: 6) { statusLabel }
            }
        }, footer: {
            Text("Read-only. Keeps accounts you've switched away from polled on their own Claude Code token.")
        })
    }

    @ViewBuilder
    private var statusLabel: some View {
        if let failure = status.failure, enabled {
            Image(systemName: "xmark.circle.fill")
                .foregroundStyle(.red).font(.system(size: 12))
            Text("Couldn't read: \(failure). Turn off and on to retry.")
                .font(.caption).foregroundStyle(.red).lineLimit(2)
        } else if enabled {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green).font(.system(size: 12))
            Text("\(status.saved) saved login\(status.saved == 1 ? "" : "s") · \(status.usable) live")
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
        } else {
            Image(systemName: "person.2")
                .foregroundStyle(.tertiary).font(.system(size: 12))
            Text("Off")
                .font(.caption).foregroundStyle(.tertiary).lineLimit(1)
        }
    }
}

/// Opt-in: also read Claude Desktop's credential. When on, Pacer decrypts
/// Claude Desktop's `safeStorage` token cache (read-only) and the poller
/// uses whichever of it or the Claude Code token is freshest — so Pacer
/// keeps working for Desktop/chat-only users and across Claude Code's idle
/// token gaps. Off by default; turning it on triggers the one-time
/// "Claude Safe Storage" keychain approval, which the Test run surfaces.
private struct DesktopCredentialsCard: View {
    @AppStorage(PacerSettings.Key.desktopCredentialsEnabled, store: PacerSettings.store)
    private var enabled: Bool = false

    @State private var testResult: TestResult?
    @State private var testInProgress = false
    /// The Desktop installs Pacer found (#295), loaded off the main thread:
    /// discovery lists the running processes and a few folders.
    @State private var installs: [InstallRow] = []
    /// Folders the user added, which discovery reads back. Plain `@State`
    /// mirrored to the store rather than `@AppStorage`, which has no
    /// string-array form.
    @State private var extraFolders: [String] = PacerPreferences.desktopExtraDataDirectories(
        from: PacerSettings.store)
    @State private var addingFolder = false
    @State private var folderDraft = ""

    private enum TestResult: Equatable {
        case success(fiveHourPct: Double?, sevenDayPct: Double?)
        case failure(message: String)
    }

    struct InstallRow: Identifiable, Equatable {
        let id: String
        let label: String
        let path: String
        let signedIn: Bool
        let added: Bool
    }

    var body: some View {
        PacerCard("Claude Desktop credentials", content: {
            VStack(alignment: .leading, spacing: 10) {
                Toggle("Use Claude Desktop credentials", isOn: $enabled)
                    .onChange(of: enabled) { _, on in
                        testResult = nil
                        // Surface the one-time keychain approval right away,
                        // and confirm the token actually works.
                        if on { runTest() }
                    }
                HStack(spacing: 8) {
                    statusLabel
                    Spacer(minLength: 8)
                    Button("Test") { runTest() }
                        .pacerDenseControl()
                        .disabled(testInProgress || !enabled)
                }
                // One install is the card it always was; several list
                // themselves, each by its folder.
                if installs.count > 1 {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(installs) { install in installRow(install) }
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Lets Pacer keep working when you use Claude Desktop / general chat rather than the Claude Code CLI. Pacer decrypts Desktop's stored token (read-only — it never refreshes or writes it) and uses whichever of Desktop or Claude Code is freshest.")
                Text("Turning this on triggers a one-time macOS keychain approval for “Claude Safe Storage” — click Always Allow so Pacer can read it silently afterward.")
                    .padding(.top, 2)
                Text("Chat, and sessions that run in Anthropic's cloud, keep no token record on this Mac. They count only toward account usage.")
                    .padding(.top, 2)
                addFolderControl
                    .padding(.top, 4)
            }
        })
        .task(id: extraFolders) { await loadInstalls() }
    }

    private func installRow(_ install: InstallRow) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "desktopcomputer")
                .foregroundStyle(.secondary).font(.system(size: 11))
            Text(install.label)
                .font(.system(size: 11, weight: .medium))
            Text(install.path)
                .font(.system(size: 10))
                .foregroundStyle(.tertiary)
                .lineLimit(1).truncationMode(.middle)
                .help(install.path)
            Spacer(minLength: 8)
            Text(install.signedIn ? "Signed in" : "Not signed in")
                .font(.caption)
                .foregroundStyle(install.signedIn ? .secondary : .tertiary)
            if install.added {
                Button {
                    setExtraFolders(extraFolders.filter { expand($0) != install.id })
                } label: {
                    Image(systemName: "minus.circle")
                }
                .buttonStyle(.borderless)
                .help("Stop counting this folder")
            }
        }
    }

    /// A Desktop kept outside Application Support, and not running when Pacer
    /// looked, is found only by being named here.
    @ViewBuilder private var addFolderControl: some View {
        if addingFolder {
            HStack(spacing: 8) {
                TextField("Desktop data folder, e.g. ~/ClaudeWork", text: $folderDraft)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 11))
                    .onSubmit(addFolder)
                Button("Add", action: addFolder)
                    .pacerDenseControl()
                    .disabled(folderDraft.trimmingCharacters(in: .whitespaces).isEmpty)
                Button("Cancel") { addingFolder = false; folderDraft = "" }
                    .pacerDenseControl()
            }
        } else {
            Button("Add a Desktop folder…") { addingFolder = true }
                .buttonStyle(.link)
                .font(.caption)
        }
    }

    private func setExtraFolders(_ folders: [String]) {
        PacerSettings.store.set(folders, forKey: PacerSettings.Key.desktopExtraDataDirectories)
        extraFolders = folders
        // The key holds paths, so the settings watch does not read it.
        Analytics.capture(.desktopExtraDataDirsChanged(configured: !folders.isEmpty))
    }

    private func addFolder() {
        let path = folderDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !path.isEmpty else { return }
        if !extraFolders.contains(path) { setExtraFolders(extraFolders + [path]) }
        folderDraft = ""
        addingFolder = false
    }

    private func expand(_ path: String) -> String {
        URL(fileURLWithPath: (path as NSString).expandingTildeInPath).standardizedFileURL.path
    }

    private func loadInstalls() async {
        let added = Set(extraFolders.map(expand))
        let rows = await RenderReadiness.task("settings", priority: .utility) { () -> [InstallRow] in
            let directory = DesktopSessionDirectory.shared
            directory.refresh()
            let found = directory.installs
            let labels = DesktopInstall.labels(for: found)
            return found.map { install in
                InstallRow(
                    id: install.id,
                    label: labels[install.id] ?? "Desktop",
                    path: (install.dataDirectory.path as NSString).abbreviatingWithTildeInPath,
                    signedIn: DesktopOAuth.cacheBlobs(in: install.tokenCacheFile)?.isEmpty == false,
                    added: added.contains(install.dataDirectory.path))
            }
        }.value
        installs = rows
    }

    @ViewBuilder
    private var statusLabel: some View {
        if testInProgress {
            ProgressView().pacerDenseControl()
            Text("Reading Claude Desktop…")
                .font(.caption).foregroundStyle(.secondary)
        } else if let result = testResult {
            switch result {
            case .success(let fh, let sd):
                Image(systemName: "checkmark.circle.fill")
                    .foregroundStyle(.green).font(.system(size: 12))
                Text("Working · \(formatSuccess(fiveHour: fh, sevenDay: sd))")
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            case .failure(let msg):
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.red).font(.system(size: 12))
                Text(msg).font(.caption).foregroundStyle(.red).lineLimit(3)
            }
        } else if enabled {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green).font(.system(size: 12))
            Text("On · Pacer uses Desktop when it's freshest")
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
        } else {
            Image(systemName: "desktopcomputer")
                .foregroundStyle(.tertiary).font(.system(size: 12))
            Text("Off · Pacer reads only Claude Code's token")
                .font(.caption).foregroundStyle(.tertiary).lineLimit(1)
        }
    }

    private func formatSuccess(fiveHour: Double?, sevenDay: Double?) -> String {
        let f = fiveHour.map { "5h=\(SafeInt.value($0, rounding: .toNearestOrAwayFromZero))%" } ?? "5h=—"
        let s = sevenDay.map { "7d=\(SafeInt.value($0, rounding: .toNearestOrAwayFromZero))%" } ?? "7d=—"
        return "\(f), \(s)"
    }

    /// Read Desktop's credential and run one usage call with it — proves it
    /// works and triggers the keychain approval. Forces a broken keychain +
    /// no override so the result reflects the Desktop token alone.
    private func runTest() {
        testInProgress = true
        testResult = nil
        Task { @MainActor in
            let brokenKeychain = KeychainOAuth(rawReader: { .failure(.notFound) })
            let client = OAuthClient(
                keychain: brokenKeychain,
                tokenOverride: { nil },
                desktopEnabled: { true }
            )
            let result = await client.fetchUsage()
            testInProgress = false
            testResult = Self.classify(result)
        }
    }

    private static func classify(
        _ result: Result<RateLimitSnapshot, OAuthClientError>
    ) -> TestResult {
        switch result {
        case .success(let snapshot):
            return .success(
                fiveHourPct: snapshot.fiveHour?.usedPercentage,
                sevenDayPct: snapshot.sevenDay?.usedPercentage
            )
        case .failure(.credentialsNotFound):
            return .failure(message: "No Claude Desktop credential found. Is Claude Desktop installed and signed in?")
        case .failure(.keychainAccessDenied):
            return .failure(message: "Keychain access denied. Approve the “Claude Safe Storage” prompt and retry.")
        case .failure(.tokenExpired):
            return .failure(message: "Desktop's token is expired right now — open Claude Desktop briefly to refresh it.")
        case .failure(.unauthorized):
            return .failure(message: "Anthropic rejected Desktop's token (401).")
        case .failure(.rateLimited):
            return .failure(message: "Rate-limited (429). Try again in a moment.")
        case .failure(.transport):
            return .failure(message: "Network error. Check your connection and retry.")
        default:
            return .failure(message: "Couldn't read Claude Desktop's credential. Check ~/Library/Logs/Pacer/Pacer.err.log.")
        }
    }
}

// MARK: - Token pool

/// Live view of the OAuth token pool the poller cycles through — where
/// each token comes from, which account it's tied to, when it expires,
/// its health, and a Test that routes through the poller (so it persists
/// and counts against that token's budget instead of racing it).
/// Column widths shared by the Tokens header and rows so they line up
/// exactly. SOURCE and ACCOUNT are both flexible (they split the leftover
/// evenly and are the first to truncate as the window narrows — hover to
/// see them in full); STATUS/EXPIRES/UPDATED/trash are fixed and small.
fileprivate enum TokenCol {
    static let status: CGFloat = 76
    static let expires: CGFloat = 58
    static let updated: CGFloat = 72
    static let trash: CGFloat = 24
    static let spacing: CGFloat = 12
}

#if canImport(AppKit)
/// Dismisses text-field focus when the user clicks anything that isn't a
/// text field. SwiftUI on macOS keeps a `TextField` focused until another
/// responder takes over, and a background click-catcher can't fix it —
/// opaque SwiftUI views above it swallow the click. A window-level mouse
/// monitor is the reliable route: on any left click, if the hit view
/// isn't the field editor, resign first responder (which clears the
/// SwiftUI `@FocusState` too). Clicking into an unfocused field still
/// focuses it, since the click proceeds normally afterward.
private struct DismissFocusOnOutsideClick: ViewModifier {
    @State private var monitor: Any?

    func body(content: Content) -> some View {
        content
            .onAppear {
                guard monitor == nil else { return }
                monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown]) { event in
                    guard let window = event.window else { return event }
                    let hit = window.contentView?.hitTest(event.locationInWindow)
                    // The field editor of a focused NSTextField is an NSTextView.
                    if !(hit is NSTextView) {
                        window.makeFirstResponder(nil)
                    }
                    return event
                }
            }
            .onDisappear {
                if let monitor { NSEvent.removeMonitor(monitor) }
                monitor = nil
            }
    }
}
#endif

/// A one-line shell command shown as a code block. The entire box is a
/// single click-to-copy button (flips to a checkmark + trackpad haptic).
/// The command is clipped with a right-edge fade so it's clear it runs
/// past the copy icon rather than being all there is; hover shows it in
/// full. It's deliberately not text-selectable — a stray click-drag used
/// to leave text stuck-highlighted, and copying is one click anyway.
private struct CopyableCommand: View {
    let command: String
    @State private var copied = false
    init(_ command: String) { self.command = command }

    var body: some View {
        Button(action: copy) {
            HStack(spacing: 14) {
                Image(systemName: "terminal")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Text(command)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)   // draw at full width…
                    .frame(maxWidth: .infinity, alignment: .leading) // …clipped to the box
                    .clipped()
                    .mask(
                        LinearGradient(
                            stops: [.init(color: .black, location: 0),
                                    .init(color: .black, location: 0.9),
                                    .init(color: .clear, location: 1.0)],
                            startPoint: .leading, endPoint: .trailing
                        )
                    )
                ZStack {
                    Image(systemName: "doc.on.doc").opacity(copied ? 0 : 1)
                    Image(systemName: "checkmark").foregroundStyle(.green).opacity(copied ? 1 : 0)
                }
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
                .frame(width: 18, height: 16)   // fixed → the flip can't shift layout
                .animation(.easeInOut(duration: 0.15), value: copied)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.primary.opacity(0.06)))
            .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).stroke(Color.primary.opacity(0.08), lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(copied ? "Copied!" : command)
    }

    private func copy() {
        #if canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(command, forType: .string)
        NSHapticFeedbackManager.defaultPerformer.perform(.generic, performanceTime: .now)
        #endif
        copied = true
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 1_600_000_000)
            copied = false
        }
    }
}

/// Live view of the OAuth token pool the poller cycles through — source,
/// account, expiry, health, and when each last polled; plus an inline
/// "add a token" field.
private struct TokensCard: View {
    /// The pool's gated copy (#505); actions still reach the poller.
    @State private var pool = TokenPoolStatus.dashboard
    @State private var draft: String = ""
    @State private var adding = false
    @State private var addResult: TokenTestResult?
    @State private var highlightId: String?
    @State private var switchingId: String?
    @FocusState private var fieldFocused: Bool

    var body: some View {
        PacerCard("Tokens", trailing: {
            cadenceHeader
        }, content: {
            VStack(alignment: .leading, spacing: 0) {
                if !pool.hasLoaded {
                    HStack(spacing: 6) {
                        ProgressView().pacerDenseControl()
                        Text("Loading tokens…")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 4)
                } else if pool.lanes.isEmpty {
                    Text("No tokens yet — sign into Claude Code, enable Claude Desktop below, or add one manually.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 4)
                } else {
                    if pool.accounts.count > 1 {
                        accountsSwitcher
                        Divider().opacity(0.35).padding(.top, 8).padding(.bottom, 4)
                    }
                    columnHeader
                    // "just now", "cooling" and the expiry countdown are
                    // judged against the clock, and the pool publishes only
                    // around a poll (5–10 minutes apart). The date goes into
                    // each row, so the rows see a changed input every tick.
                    // Every 15 s, held while every display sleeps (#428).
                    PacerFifteenSecondTimeline { now in
                        groupedLanes(now: now)
                    }
                }
                addTokenRow
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Pacer spreads usage polls across every token it can read for your account, so it refreshes more often while you're active without exceeding any single token's rate limit.")
                Text("Claude Code and (if enabled below) Claude Desktop are read automatically. Only *add* a token Pacer can't read here — e.g. from another Mac, where you'd run this in Terminal:")
                    .padding(.top, 2)
                CopyableCommand("security find-generic-password -s 'Claude Code-credentials' -w | jq -r .claudeAiOauth.accessToken")
                    .padding(.vertical, 6)
                Text("…then paste the result above. It must be a `user:profile` token. A token for a *different* Anthropic account is kept too — tracked as a separate account you can switch to.")
            }
        })
    }

    private var cadenceHeader: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(pool.isActive ? Color.green : Color.secondary.opacity(0.6))
                .frame(width: 7, height: 7)
            Text(cadenceText)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
    }

    private var cadenceText: String {
        // The cadence reflects the *active* account's fast pool (its own +
        // not-yet-classified tokens); secondary accounts poll on a slow sweep.
        let n = pool.lanes.filter { $0.account == .primary || $0.account == .unknown }.count
        let tokens = "\(n) token\(n == 1 ? "" : "s")"
        guard let seconds = pool.effectiveIntervalSeconds else { return tokens }
        return "Updating ~\(Self.formatInterval(seconds)) · \(tokens) · \(pool.isActive ? "active" : "idle")"
    }

    static func formatInterval(_ s: TimeInterval) -> String {
        if s < 90 { return "\(SafeInt.value(s, rounding: .toNearestOrAwayFromZero))s" }
        let m = s / 60
        return m.rounded() == m ? "\(SafeInt.value(m)) min" : String(format: "%.1f min", m)
    }

    private var columnHeader: some View {
        HStack(spacing: TokenCol.spacing) {
            Text("SOURCE").frame(maxWidth: .infinity, alignment: .leading)
            Text("ACCOUNT").frame(maxWidth: .infinity, alignment: .leading)
            Text("STATUS").frame(width: TokenCol.status, alignment: .leading)
            Text("EXPIRES").frame(width: TokenCol.expires, alignment: .leading)
            Text("UPDATED").frame(width: TokenCol.updated, alignment: .leading)
                .help("When Pacer last fetched usage with this token")
            Color.clear.frame(width: TokenCol.trash, height: 1)   // trash column (manual rows only)
        }
        .font(.system(size: 9, weight: .semibold))
        .tracking(0.5)
        .foregroundStyle(.tertiary)
        .padding(.bottom, 6)
    }

    // MARK: - Accounts (multi-account)

    /// The account switcher — one row per tracked account, showing its
    /// current usage, which is active, and a Switch action. Only shown when
    /// more than one account exists; a single-account user sees the flat
    /// token list exactly as before.
    private var accountsSwitcher: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text("ACCOUNTS")
                    .font(.system(size: 9, weight: .semibold))
                    .tracking(0.5)
                    .foregroundStyle(.tertiary)
                Text("double-click a name to rename")
                    .font(.system(size: 9))
                    .foregroundStyle(.quaternary)
            }
            ForEach(pool.accounts) { account in
                AccountSwitchRow(
                    account: account,
                    showsClients: pool.accounts.count > 1,
                    switching: switchingId == account.id,
                    onSwitch: { switchTo(account.id) },
                    onRename: { name in
                        Task { await TokenPoolStatus.shared.renameAccount(id: account.id, to: name) }
                    }
                )
            }
        }
    }

    /// Token rows, grouped under their account when more than one exists.
    @ViewBuilder private func groupedLanes(now: Date) -> some View {
        if pool.accounts.count > 1 {
            ForEach(pool.accounts) { account in
                let rows = lanes(for: account.id)
                if !rows.isEmpty {
                    accountGroupLabel(account)
                    ForEach(rows) { lane in
                        Divider().opacity(0.35)
                        TokenLaneRow(lane: lane, highlighted: lane.id == highlightId, now: now)
                    }
                }
            }
            let pending = pool.lanes.filter { $0.accountKey == nil }
            if !pending.isEmpty {
                groupLabelText("CHECKING…")
                ForEach(pending) { lane in
                    Divider().opacity(0.35)
                    TokenLaneRow(lane: lane, highlighted: lane.id == highlightId, now: now)
                }
            }
        } else {
            ForEach(pool.lanes) { lane in
                Divider().opacity(0.35)
                TokenLaneRow(lane: lane, highlighted: lane.id == highlightId, now: now)
            }
        }
    }

    private func lanes(for accountKey: String) -> [TokenLaneStatus] {
        pool.lanes.filter { $0.accountKey == accountKey }
    }

    private func accountGroupLabel(_ account: AccountStatusSummary) -> some View {
        groupLabelText(account.isActive
            ? "\(account.displayName.uppercased())  ·  ACTIVE"
            : account.displayName.uppercased())
    }

    private func groupLabelText(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 9, weight: .semibold))
            .tracking(0.5)
            .foregroundStyle(Color.accentColor.opacity(0.85))
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, 8)
            .padding(.bottom, 2)
    }

    private func switchTo(_ id: String) {
        guard switchingId == nil else { return }
        switchingId = id
        Task { @MainActor in
            await TokenPoolStatus.shared.setActiveAccount(id: id)
            switchingId = nil
        }
    }

    private var addTokenRow: some View {
        VStack(alignment: .leading, spacing: 6) {
            Divider().opacity(0.35).padding(.top, 4)
            HStack(spacing: 8) {
                TextField("Paste a token to add (e.g. from another Mac)", text: $draft)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 11, design: .monospaced))
                    .focused($fieldFocused)
                    .onSubmit(add)
                    .onChange(of: draft) { _, _ in addResult = nil }
                if adding {
                    ProgressView().pacerDenseControl()
                } else {
                    Button("Add", action: add)
                        .pacerDenseControl()
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if let addResult { addResultLabel(addResult) }
        }
        .padding(.top, 8)
    }

    @ViewBuilder private func addResultLabel(_ r: TokenTestResult) -> some View {
        switch r {
        case .success(let fh, let sd):
            addLabel("checkmark.circle.fill", .green, "Added · \(Self.usage(fh, sd))")
        case .alreadyTracked(let source, let fp):
            addLabel("info.circle.fill", .gray, "Already tracking this — it's your \(Self.sourceName(source)) token (…\(String(fp.suffix(4)))).")
        case .otherAccount:
            addLabel("person.2.circle.fill", .purple, "Added as a separate account — switch to it in Accounts above.")
        case .failure(let reason):
            addLabel("xmark.circle.fill", .red, reason)
        case .unavailable:
            addLabel("xmark.circle.fill", .red, "Pacer's poller isn't running — try again in a moment.")
        }
    }

    private func addLabel(_ icon: String, _ color: Color, _ text: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: icon).foregroundStyle(color).font(.system(size: 11))
            Text(text).font(.caption).foregroundStyle(color).lineLimit(2)
        }
    }

    private static func usage(_ fh: Double?, _ sd: Double?) -> String {
        let f = fh.map { "5h \(SafeInt.value($0, rounding: .toNearestOrAwayFromZero))%" } ?? "5h —"
        let s = sd.map { "7d \(SafeInt.value($0, rounding: .toNearestOrAwayFromZero))%" } ?? "7d —"
        return "\(f), \(s)"
    }

    private static func sourceName(_ s: CredentialCandidate.Source) -> String {
        switch s {
        case .keychain: return "Claude Code"
        case .desktop:  return "Claude Desktop"
        case .override: return "manually-added"
        case .held:     return "saved"
        case .parked:   return "switcher (signed out)"
        }
    }

    private func add() {
        let token = draft
        guard !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        adding = true
        addResult = nil
        Task { @MainActor in
            let r = await TokenPoolStatus.shared.addManualToken(token)
            adding = false
            fieldFocused = false
            addResult = r   // NB: don't clear `draft` — onChange would wipe this.
            if case .alreadyTracked(_, let fp) = r {
                highlightId = fp
                Task { @MainActor in
                    try? await Task.sleep(nanoseconds: 2_500_000_000)
                    if highlightId == fp { highlightId = nil }
                }
            }
        }
    }
}

/// One account in the switcher: its name + plan, current 5h/7d usage, and
/// either an "Active" badge or a "Switch" button. Switching makes this the
/// account whose usage drives the menu bar, dashboard, and alerts.
private struct AccountSwitchRow: View {
    let account: AccountStatusSummary
    /// Whether to name the other clients on this account (#245). Only with
    /// more than one account: with one, there is nothing to tell apart, and
    /// the row stays the one it always was.
    let showsClients: Bool
    let switching: Bool
    let onSwitch: () -> Void
    /// Renaming lives here rather than on the dashboard card: this is the
    /// screen you open to configure an account, and the card is a readout.
    let onRename: (String) -> Void

    var body: some View {
        PacerAccountRow(model: .init(
            name: account.displayName,
            plan: account.planLabel,
            subtitle: subtitle,
            fiveHourPercent: account.fiveHourPct,
            sevenDayPercent: account.sevenDayPct,
            hasFiveHour: !account.hasNoFiveHourWindow,
            isActive: account.isActive,
            // Read here, in this row's own body, so a Desktop starting or
            // timing out redraws the row.
            clients: showsClients
                ? PacerClientChip.others(AccountClientsMonitor.shared.active(on: account.id))
                : []
        ), onRename: PacerRenameAction(onRename)) {
            if account.isActive {
                Text("Active")
                    .font(.system(size: 10, weight: .medium))
                    .foregroundStyle(.green)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Capsule().fill(Color.green.opacity(0.16)))
            } else if switching {
                ProgressView().pacerDenseControl().frame(width: 60)
            } else {
                Button("Switch", action: onSwitch)
                    .pacerDenseControl()
                    .frame(width: 60)
            }
        }
    }

    private var subtitle: String {
        var parts: [String] = []
        if let org = account.organizationId, !org.isEmpty { parts.append("org …\(String(org.suffix(4)))") }
        parts.append("\(account.laneCount) token\(account.laneCount == 1 ? "" : "s")")
        return parts.joined(separator: " · ")
    }
}

/// One row in the token pool. Manually-added rows carry a Remove button;
/// auto-sourced rows don't (they'd just be rediscovered).
private struct TokenLaneRow: View {
    let lane: TokenLaneStatus
    let highlighted: Bool
    /// The clock the row's relative times and status are judged against.
    let now: Date
    @State private var removing = false

    var body: some View {
        HStack(spacing: TokenCol.spacing) {
            HStack(spacing: 7) {
                Image(systemName: Self.icon(lane.source))
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .frame(width: 15)
                VStack(alignment: .leading, spacing: 1) {
                    Text(Self.name(lane.source))
                        .font(.system(size: 12, weight: .medium))
                        .lineLimit(1)
                    Text("#\(lane.priority + 1) · \(lane.id)")
                        .font(.system(size: 9))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help("Token fingerprint \(lane.id)")
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Text(lane.organizationId ?? "—")
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
                .frame(maxWidth: .infinity, alignment: .leading)
                .help(lane.organizationId ?? "")

            statusPill
                .frame(width: TokenCol.status, alignment: .leading)

            Text(expiresText)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: TokenCol.expires, alignment: .leading)

            Text(updatedText)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: TokenCol.updated, alignment: .leading)

            removeControl
                .frame(width: TokenCol.trash, alignment: .trailing)
        }
        .padding(.vertical, 7)
        .background(
            // Bleed the highlight outward so it wraps the source icon and
            // reaches the card edges, without shifting the row content.
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(highlighted ? Color.accentColor.opacity(0.16) : Color.clear)
                .padding(.horizontal, -10)
        )
        .animation(.easeInOut(duration: 0.25), value: highlighted)
    }

    // Always occupies the trash column's width (even for auto rows with no
    // button) so every row's columns line up with the header.
    private var removeControl: some View {
        Group {
            if lane.source == .override {
                Button { remove() } label: {
                    Image(systemName: "trash").font(.system(size: 11))
                }
                .buttonStyle(.borderless)
                .foregroundStyle(.secondary)
                .disabled(removing)
                .help("Remove this manually-added token")
            } else {
                Color.clear.frame(width: 1, height: 1)
            }
        }
    }

    private func remove() {
        removing = true
        Task { @MainActor in
            await TokenPoolStatus.shared.removeManualToken(id: lane.id)
        }
    }

    private var statusPill: some View {
        let info = statusInfo
        return Text(info.0)
            .font(.system(size: 10, weight: .medium))
            .foregroundStyle(info.1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Capsule().fill(info.1.opacity(0.14)))
            .help(lane.refusedReason ?? "")
    }

    private var statusInfo: (String, Color) {
        if let exp = lane.expiresAt, exp < now { return ("expired", .red) }
        if lane.refusedReason != nil, let cd = lane.cooldownUntil, cd > now { return ("refused", .red) }
        if lane.account == .secondary { return ("tracked", .purple) }
        if let cd = lane.cooldownUntil, cd > now { return ("cooling", .orange) }
        if lane.account == .primary { return ("active", .green) }
        return ("pending", .gray)
    }

    private var expiresText: String {
        guard let exp = lane.expiresAt else { return "—" }
        if exp < now { return "expired" }
        return Self.relative.localizedString(for: exp, relativeTo: now)
    }

    private var updatedText: String {
        guard let last = lane.lastPolledAt else { return "never" }
        if abs(now.timeIntervalSince(last)) < 10 { return "just now" }
        return Self.relative.localizedString(for: last, relativeTo: now)
    }

    private static let relative: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .abbreviated
        return f
    }()

    private static func name(_ s: CredentialCandidate.Source) -> String {
        switch s {
        case .keychain: return "Claude Code"
        case .desktop:  return "Claude Desktop"
        case .override: return "Manual"
        case .held:     return "Saved by Pacer"
        // A login the account switcher has stashed — a real Claude Code
        // credential, just not the one signed in right now.
        case .parked:   return "Switcher"
        }
    }

    private static func icon(_ s: CredentialCandidate.Source) -> String {
        switch s {
        case .keychain: return "terminal"
        case .desktop:  return "desktopcomputer"
        case .override: return "key.fill"
        case .held:     return "lock.fill"
        case .parked:   return "arrow.left.arrow.right"
        }
    }
}

// MARK: - Storage

/// Disk footprint of the data Pacer touches. Measured off the main
/// actor on appear (Claude's logs run to gigabytes) and rendered as a
/// small breakdown. Read-only — it never writes or deletes anything,
/// least of all Claude's transcripts.
private struct StorageCard: View {
    @State private var snapshot: StorageSnapshot?
    @State private var didMeasure = false

    var body: some View {
        PacerCard("Storage", content: {
            if let snapshot {
                VStack(alignment: .leading, spacing: 10) {
                    StorageRow(label: "Pacer database", bytes: snapshot.pacerDatabaseBytes)
                    StorageRow(label: "Pacer logs", bytes: snapshot.pacerLogsBytes)
                    Divider()
                    StorageRow(
                        label: "Claude Code logs",
                        bytes: snapshot.claudeLogsBytes,
                        detail: "\(snapshot.claudeLogFileCount.formatted()) file\(snapshot.claudeLogFileCount == 1 ? "" : "s")"
                    )
                }
            } else if didMeasure {
                Text("Couldn't measure storage.")
                    .foregroundStyle(.secondary)
            } else {
                HStack(spacing: 8) {
                    ProgressView().pacerDenseControl()
                    Text("Measuring…").foregroundStyle(.secondary)
                }
            }
        }, footer: {
            Text("Pacer's database is the usage history it derives from Claude Code's logs — both stay on your Mac. The Claude Code logs are the raw transcripts Pacer reads; it never modifies or deletes them.")
        })
        .task {
            // Re-measure each time the Settings tab appears — sizes drift
            // as you keep using Claude Code, and this is cheap (it stats
            // files, never reads them).
            let storeURL = try? PacerStore.storeURL()
            let logsDir = FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("Library/Logs/Pacer")
            let claudeDirs = (try? ClaudePathResolver().resolve())?
                .map(\.projectsDirectory) ?? []
            let snap = await RenderReadiness.task("settings", priority: .utility) {
                StorageInspector.snapshot(
                    storeURL: storeURL,
                    logsDirectory: logsDir,
                    claudeProjectsDirectories: claudeDirs
                )
            }.value
            snapshot = snap
            didMeasure = true
        }
    }
}

/// One "label … size" line in the Storage card. Optional `detail` sits
/// quietly after the label (e.g. a file count).
private struct StorageRow: View {
    let label: String
    let bytes: Int64
    var detail: String? = nil

    var body: some View {
        HStack(spacing: 8) {
            Text(label).foregroundStyle(.primary)
            if let detail {
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 16)
            Text(pacerBytes(bytes))
                .monospacedDigit()
                .foregroundStyle(.secondary)
        }
    }
}

private struct DatabaseCard: View {
    private var storeURL: URL? { try? PacerStore.storeURL() }

    var body: some View {
        PacerCard("Database") {
            if let url = storeURL {
                PathRow(path: url.path) {
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                } buttonLabel: {
                    Text("Show in Finder")
                }
            } else {
                Text("App Group container unavailable.")
                    .foregroundStyle(.secondary)
            }
        }
    }
}

private struct LogsCard: View {
    private var logsDirURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/Pacer")
    }

    var body: some View {
        PacerCard("Logs") {
            PathRow(path: logsDirURL.path) {
                NSWorkspace.shared.open(logsDirURL)
            } buttonLabel: {
                Text("Open in Finder")
            }
        }
    }
}

/// Path label + trailing action button, used twice in the Storage
/// card. Path text truncates at the middle so the user can always
/// see both the home-directory prefix and the leaf filename.
private struct PathRow<ButtonLabel: View>: View {
    let path: String
    let action: () -> Void
    @ViewBuilder let buttonLabel: () -> ButtonLabel

    var body: some View {
        HStack {
            Text(path)
                .font(.system(.caption, design: .monospaced))
                .lineLimit(1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .foregroundStyle(.secondary)
            Spacer()
            Button(action: action) {
                buttonLabel()
            }
        }
    }
}

// MARK: - Labeled-control row

/// Two-column row for "Label: Control" pairs inside a PacerCard.
/// Mirrors macOS Form's leading-aligned label / trailing-aligned
/// control layout, but inside our card surface so the visual stays
/// consistent with the rest of the app.
private struct LabeledControlRow<Control: View>: View {
    let label: String
    @ViewBuilder let control: () -> Control

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label)
                .foregroundStyle(.primary)
            Spacer(minLength: 16)
            control()
        }
    }
}

// MARK: - Local API & metrics server

/// Opt-in HTTP server for third-party integrations + observability scraping.
/// Off by default, loopback-bound; the user can widen the address, set a port,
/// and require a bearer token. Editing port/host/token is staged in `@State`
/// drafts and committed via "Save & restart" (so a half-typed port doesn't
/// thrash the listener); the enable toggle applies immediately.
/// The two telemetry toggles (docs/telemetry-plan.md). Both default to on;
/// they are read on every send, so a change applies at once. "Crash reports
/// and performance" is Sentry, "Usage data" is PostHog (`TelemetryConsent`).
/// A change by the user ends the one-time migration hold, so the toggles go
/// through bindings that say so. Terse by design: the README's privacy
/// section lists exactly what is sent.
private struct TelemetryCard: View {
    @AppStorage(PacerSettings.Key.telemetryCrashReports, store: PacerSettings.store)
    private var crashReports: Bool = true
    @AppStorage(PacerSettings.Key.telemetryUsageData, store: PacerSettings.store)
    private var usageData: Bool = true

    var body: some View {
        PacerCard("Sharing with Pacer", content: {
            VStack(alignment: .leading, spacing: 10) {
                Toggle("Crash reports and performance", isOn: userChange($crashReports))
                Toggle("Usage data", isOn: userChange($usageData))
                HStack {
                    Button(FeedbackCopy.menuItem) { FeedbackWindow.shared.show(from: .settings) }
                        .pacerDenseControl()
                    Spacer()
                    Link("What is sent",
                         destination: URL(string: "https://github.com/ericandrechek/Pacer#privacy")!)
                        .font(.caption)
                }
            }
        })
    }

    private func userChange(_ binding: Binding<Bool>) -> Binding<Bool> {
        Binding(get: { binding.wrappedValue }, set: { on in
            binding.wrappedValue = on
            TelemetryConsent.userChangedToggle(store: PacerSettings.store)
            // Read back here, on main, from the store just written: sends on
            // other threads then see a toggle turned off at once, and the
            // session and PostHog link follow without waiting for the store's
            // notification (#505).
            TelemetryConsent.noteToggleWritten(store: PacerSettings.store)
            TelemetryController.shared.togglesWritten()
            AnalyticsController.shared.toggleWritten()
        })
    }
}

private struct APIServerCard: View {
    @AppStorage(PacerSettings.Key.apiEnabled, store: PacerSettings.store)
    private var enabled: Bool = false
    @AppStorage(PacerSettings.Key.apiPort, store: PacerSettings.store)
    private var savedPort: Int = 7223
    @AppStorage(PacerSettings.Key.apiBindHost, store: PacerSettings.store)
    private var savedHost: String = "127.0.0.1"
    @AppStorage(PacerSettings.Key.apiToken, store: PacerSettings.store)
    private var savedToken: String = ""

    @ObservedObject private var status = PacerAPIServerStatus.shared

    @State private var draftPort: String = "7223"
    @State private var draftHost: String = "127.0.0.1"
    @State private var draftToken: String = ""

    private var isDirty: Bool {
        draftPort != String(savedPort) || draftHost != savedHost || draftToken != savedToken
    }
    private var portIsValid: Bool {
        if let port = Int(draftPort) { return (1...65535).contains(port) }
        return false
    }
    private func isLoopback(_ host: String) -> Bool {
        ["127.0.0.1", "::1", "localhost"].contains(host.trimmingCharacters(in: .whitespaces))
    }
    private var exposedWithoutToken: Bool {
        !isLoopback(draftHost) && draftToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        PacerCard("Local API & metrics server", content: {
            VStack(alignment: .leading, spacing: 14) {
                Toggle("Enable local API & metrics server", isOn: $enabled)
                    .onChange(of: enabled) { _, _ in notifyServer() }

                HStack(spacing: 8) {
                    Circle()
                        .fill(status.isError ? Color.red : (enabled ? Color.green : Color.secondary))
                        .frame(width: 8, height: 8)
                    Text(status.text)
                        .font(.caption)
                        .foregroundStyle(status.isError ? Color.red : Color.secondary)
                }

                Divider().opacity(0.4)

                LabeledControlRow(label: "Port") {
                    TextField("7223", text: $draftPort)
                        .frame(width: 90)
                        .multilineTextAlignment(.trailing)
                        .onSubmit { saveAndApply() }
                }
                LabeledControlRow(label: "Bind address") {
                    TextField("127.0.0.1", text: $draftHost)
                        .frame(width: 160)
                        .multilineTextAlignment(.trailing)
                        .onSubmit { saveAndApply() }
                }
                LabeledControlRow(label: "Token (optional)") {
                    HStack(spacing: 6) {
                        TextField("none", text: $draftToken)
                            .font(.system(size: 11, design: .monospaced))
                            .frame(width: 200)
                        Button("Generate") { draftToken = Self.randomToken() }
                            .pacerDenseControl()
                    }
                }

                if exposedWithoutToken {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.yellow)
                        Text("This address is reachable from other devices and no token is set — anyone on your network could read your usage data. Set a token, or use 127.0.0.1.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }

                HStack(spacing: 8) {
                    Spacer(minLength: 8)
                    if isDirty {
                        Text("Unsaved changes").font(.caption).foregroundStyle(.secondary)
                    }
                    Button("Save & restart") { saveAndApply() }
                        .pacerDenseControl()
                        .keyboardShortcut(.defaultAction)
                        .disabled(!isDirty || !portIsValid)
                }

                if enabled {
                    Divider().opacity(0.4)
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(["/v1/snapshot", "/v1/accounts", "/v1/session",
                                 "/v1/limits/history", "/metrics", "/v1/stream"], id: \.self) { path in
                            // Verbatim: interpolated into a localized `Text`, the
                            // port is formatted as a number ("7,223"), and the
                            // URL someone copies does not work.
                            Text(verbatim: "http://\(savedHost):\(savedPort)\(path)")
                                .font(.system(size: 11, design: .monospaced))
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Exposes the same data the dashboard shows over local HTTP, so third-party apps (Stream Deck, scripts) and observability scrapers can read it without parsing Claude's logs themselves. Off by default; bound to loopback unless you widen the address.")
                Text("`GET /v1/snapshot` full JSON · `GET /metrics` Prometheus (point Grafana Alloy here) · `GET /v1/stream` Server-Sent Events · `GET /healthz` liveness")
                    .padding(.top, 2)
                Text("`GET /v1/accounts` lists accounts. `/v1/usage/daily` and `/v1/usage/models` report every account unless you pass `?account=<id>`; the dashboard's scope switcher does not affect them.")
                Text("`GET /v1/limits/history?hours=24&bucket=15m` is every window's utilization over time, with a cycle index so a reset is never read as a slope.")
                Text(verbatim: "curl -s http://127.0.0.1:\(savedPort)/v1/snapshot\(savedToken.isEmpty ? "" : " -H 'Authorization: Bearer \(savedToken)'")")
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
            }
        })
        .onAppear { syncDrafts() }
    }

    private func syncDrafts() {
        draftPort = String(savedPort)
        draftHost = savedHost
        draftToken = savedToken
    }

    private func saveAndApply() {
        guard let port = Int(draftPort), (1...65535).contains(port) else { return }
        let host = draftHost.trimmingCharacters(in: .whitespaces)
        savedPort = port
        savedHost = host.isEmpty ? "127.0.0.1" : host
        savedToken = draftToken.trimmingCharacters(in: .whitespacesAndNewlines)
        syncDrafts()
        notifyServer()
    }

    private func notifyServer() {
        NotificationCenter.default.post(name: .pacerAPIServerSettingsChanged, object: nil)
    }

    private static func randomToken() -> String {
        let chars = Array("abcdefghijklmnopqrstuvwxyz0123456789")
        return String((0..<32).map { _ in chars.randomElement()! })
    }
}


// MARK: - Claude Code skill

/// The `pacer` skill, two ways (#132): Pacer's Claude Code plugin, or a copy
/// Pacer puts in `~/.claude/skills/` on a click and keeps in step with the app.
///
/// The plugin installs three ways, all through Claude Code's own installer:
/// the command, copied to run in Terminal; the Install button, which runs it
/// once the user confirms what it changes (it writes Claude Code's
/// `settings.json`, so never without that: AGENTS.md); and
/// `pacer plugin install`. Moving from the copy to the plugin removes the copy
/// only when it is Pacer's own and unedited, nothing the user wrote points at
/// it, and they confirm (`SkillMigration`).
struct ClaudeSkillCard: View {
    /// Everything the card shows: read from disk by `refresh`, or fixed for
    /// a render of a state this Mac is not in (`LiveRenderMode`'s `skill` page).
    struct Snapshot {
        var status: ClaudeSkillInstaller.Status
        var plugin: ClaudePlugin.State
        var offer: SkillMigration.Offer
        /// Lines in the user's CLAUDE.md or rules that point into the copy.
        var references: [SkillPathReference]
        /// This app's marketing version, which a release's plugin carries.
        var appVersion: String?
    }

    enum InstallPhase: Equatable {
        case idle, installing
        case installed
        case failed(String)
    }

    private let fixed: Snapshot?
    @State private var snapshot: Snapshot?
    @State private var phase: InstallPhase
    @State private var failure: String?
    @State private var busy = false
    /// Which line's Copy button was just pressed.
    @State private var copied: String?
    /// The removal the confirmation dialog is asking about: the files it lists.
    @State private var removal: SkillMigration.Confirmation?
    /// The install the confirmation dialog is asking about: which `claude`.
    @State private var installPlan: ClaudePluginInstall.Plan?

    init(fixed: Snapshot? = nil, phase: InstallPhase = .idle) {
        self.fixed = fixed
        _snapshot = State(initialValue: fixed)
        _phase = State(initialValue: phase)
    }

    private var installer: ClaudeSkillInstaller? { ClaudeSkillInstaller.bundled() }
    private var status: ClaudeSkillInstaller.Status? { snapshot?.status }
    private var plugin: ClaudePlugin.State { snapshot?.plugin ?? .notInstalled }
    private var offer: SkillMigration.Offer { snapshot?.offer ?? .none }
    private var references: [SkillPathReference] { snapshot?.references ?? [] }
    private var pluginIsOlder: Bool { Self.isOlder(plugin.version, than: snapshot?.appVersion) }

    var body: some View {
        PacerCard("Claude Code skill", content: {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 8) {
                    Circle().fill(dotColor).frame(width: 8, height: 8)
                    Text(statusText)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                if hasCopy, let status {
                    Text(status.destination.path.replacingOccurrences(
                        of: NSHomeDirectory(), with: "~"))
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }

                if let failure {
                    Text(failure).font(.caption).foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }

                pluginSection

                if hasCopy, !plugin.isDelivering {
                    Divider().opacity(0.4)
                    VStack(alignment: .leading, spacing: 6) {
                        Text("Add this line to `~/.claude/CLAUDE.md` so Claude paces long runs without being asked:")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        commandLine(ClaudeSkillInstaller.claudeMdImportLine)
                        Text("It points at a file Pacer keeps current, so it never needs re-pasting.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }

                if hasCopy || !plugin.isInstalled {
                    HStack(spacing: 8) {
                        Spacer(minLength: 8)
                        if hasCopy {
                            Button("Reveal") { reveal() }
                                .pacerDenseControl()
                        }
                        if case .removeCopy(let files) = offer {
                            Button("Remove Copy…") { removal = .init(confirming: files) }
                                .pacerDenseControl()
                        } else if hasCopy {
                            // Removing the copy under an import would leave the
                            // import broken (#132): the lines go first.
                            Button("Remove") { perform { try $0.uninstall() } }
                                .pacerDenseControl()
                                .disabled(busy || !references.isEmpty)
                                .help(references.isEmpty ? ""
                                      : "Delete the lines in ~/.claude/CLAUDE.md that point at it first.")
                        }
                        // Copying beside an installed plugin would load the skill twice.
                        if !plugin.isInstalled {
                            Button(primaryLabel) { perform { try $0.install() } }
                                .pacerDenseControl()
                                .disabled(busy || installer == nil || status?.state == .upToDate)
                        }
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text("Teaches Claude Code to read your usage from Pacer and pace a long run against it: report every window, gate a fan-out of subagents on one cheap shared read, and wait out a reset instead of losing the run. Works with the local API on or off.")
                Text("The plugin updates with `\(ClaudePlugin.updateCommand)`; in a terminal, `pacer plugin status` says which one Claude Code has. Pacer keeps a copy in step with the app, and leaves a file you edit alone until you press Overwrite.")
                    .padding(.top, 2)
            }
        })
        .alert("Remove the copy in ~/.claude/skills?",
               isPresented: Binding(get: { removal != nil }, set: { if !$0 { removal = nil } }),
               presenting: removal) { confirmation in
            Button("Remove Copy", role: .destructive) { removeCopy(confirmation) }
            Button("Cancel", role: .cancel) {}
        } message: { confirmation in
            Text("The plugin carries the same skill. Removes \(confirmation.files.joined(separator: ", ")) and the pacer link from ~/.claude/skills/pacer. Anything that still runs ~/.claude/skills/pacer/pacer stops working: Pacer checked ~/.claude/CLAUDE.md and ~/.claude/rules, not your projects.")
        }
        .onAppear(perform: refresh)
        // The launch-time re-sync after an update runs in the background and
        // can finish after this card appeared, and the file can be edited by
        // hand while Pacer runs. Either left "Update available" or a stale
        // "Installed" on screen until Settings was reopened. Installing the
        // plugin in Terminal happens outside Pacer, so coming back re-reads too.
        .onReceive(NotificationCenter.default.publisher(for: .pacerClaudeSkillDidSync)) { _ in
            refresh()
        }
        .onReceive(NotificationCenter.default.publisher(
            for: NSApplication.didBecomeActiveNotification)) { _ in refresh() }
    }

    // MARK: Plugin

    @ViewBuilder
    private var pluginSection: some View {
        switch (plugin, offer) {
        case (.notInstalled, _):
            VStack(alignment: .leading, spacing: 6) {
                Text(hasCopy
                     ? "Also available as a Claude Code plugin, which needs no line in CLAUDE.md. Install it, or run this in Terminal; then remove the copy here:"
                     : "Install it as a Claude Code plugin, or run this in Terminal:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Text(ClaudePlugin.installCommand)
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                    Button(copied == ClaudePlugin.installCommand ? "Copied" : "Copy") {
                        copy(ClaudePlugin.installCommand)
                    }
                    .pacerDenseControl()
                    Button("Install…") { askToInstall() }
                        .pacerDenseControl()
                        .disabled(phase == .installing)
                }
                switch phase {
                case .installing:
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text("Installing with Claude Code…").font(.caption).foregroundStyle(.secondary)
                    }
                case .failed(let message):
                    Text(message).font(.caption).foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                case .idle, .installed:
                    EmptyView()
                }
            }
            .alert("Install the Pacer plugin?",
                   isPresented: Binding(get: { installPlan != nil }, set: { if !$0 { installPlan = nil } }),
                   presenting: installPlan) { plan in
                // The user's yes is this button: nothing runs without it.
                Button("Install") { install(plan) }
                Button("Cancel", role: .cancel) {}
            } message: { plan in
                Text(verbatim: "Pacer runs Claude Code's own installer:\n\(plan.commandLine)\n\nIt "
                     + ClaudePluginInstall.changes.joined(separator: ", ") + ".")
            }
        case (_, .blocked(let references)):
            VStack(alignment: .leading, spacing: 6) {
                Text("To remove the copy, first delete these lines. The plugin loads the same note into every session:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                ForEach(Array(references.enumerated()), id: \.offset) { _, ref in
                    // Verbatim: the user's own line, backticks and all.
                    Text(verbatim: "\(ref.file.path.replacingOccurrences(of: NSHomeDirectory(), with: "~")):\(ref.line)  \(ref.text)")
                        .font(.system(size: 11, design: .monospaced))
                        .textSelection(.enabled)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
        case (_, .keepEdited):
            Text("The copy has your edits, so Pacer leaves it. Delete it yourself once you have moved them.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        case (.installed(_, let enabled), _) where enabled != true:
            VStack(alignment: .leading, spacing: 6) {
                Text("The plugin is turned off. To turn it on:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                commandLine("claude plugin enable \(ClaudePlugin.pluginId)")
            }
        case (.installed, _) where pluginIsOlder:
            VStack(alignment: .leading, spacing: 6) {
                Text("This Pacer is newer than the plugin. To update it:")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                commandLine(ClaudePlugin.updateCommand)
            }
        case (.installed, _) where phase == .installed:
            Text("New Claude Code sessions load it; /reload-plugins loads it in a running one.")
                .font(.caption)
                .foregroundStyle(.secondary)
        default:
            EmptyView()
        }
    }

    /// A command or line to paste, with its Copy button.
    private func commandLine(_ text: String) -> some View {
        HStack(spacing: 8) {
            Text(text)
                .font(.system(size: 11, design: .monospaced))
                .textSelection(.enabled)
            Button(copied == text ? "Copied" : "Copy") { copy(text) }
                .pacerDenseControl()
        }
    }

    // MARK: State

    private var hasCopy: Bool { status?.isInstalled ?? false }

    private var dotColor: Color {
        if plugin.isDelivering {
            return hasCopy || pluginIsOlder ? .yellow : .green
        }
        switch status?.state {
        case .upToDate:                 return .green
        case .outdated, .modified:      return .yellow
        case .foreign:                  return .red
        default:                        return plugin.isInstalled ? .yellow : .secondary
        }
    }

    private var statusText: String {
        guard let status else { return "Checking…" }
        if plugin.isDelivering {
            let version = plugin.version.map { " · \($0)" } ?? ""
            return hasCopy
                ? "Installed twice: as the plugin\(version) and as a copy, so Claude sees the skill twice."
                : "Installed as a plugin\(version)"
        }
        switch status.state {
        case .unavailable:
            return "Not available in this build."
        case .notInstalled:
            return plugin.isInstalled ? "Plugin installed, turned off." : "Not installed."
        case .upToDate:
            return "Installed · \(status.bundledVersion)"
        case .outdated(let installed):
            return "Update available · installed \(installed), bundled \(status.bundledVersion)"
        case .modified(let installed):
            return "Edited locally · installed \(installed). Pacer will not overwrite it."
        case .foreign:
            return "Something else is installed at this path. Move it aside first."
        }
    }

    private var primaryLabel: String {
        switch status?.state {
        case .outdated:  return "Update"
        case .modified:  return "Overwrite"
        case .upToDate:  return "Installed"
        case .foreign:   return "Replace"
        default:         return "Copy into ~/.claude/skills"
        }
    }

    /// `0.9.12` before `0.9.13`; anything unparseable is not "older".
    private static func isOlder(_ version: String?, than other: String?) -> Bool {
        func parts(_ v: String?) -> [Int]? {
            guard let v else { return nil }
            let p = v.split(separator: ".").map { Int($0) }
            return p.contains(nil) || p.isEmpty ? nil : p.compactMap { $0 }
        }
        guard let a = parts(version), let b = parts(other) else { return false }
        return a.lexicographicallyPrecedes(b)
    }

    // MARK: Actions

    private func refresh() {
        guard fixed == nil else { return }
        let claude = ClaudePlugin.forUser()
        snapshot = Snapshot(
            status: installer?.status()
                ?? ClaudeSkillInstaller.Status(state: .unavailable, bundledVersion: "",
                                               destination: URL(fileURLWithPath: "/")),
            plugin: claude.state(),
            offer: installer.map { SkillMigration.offer(installer: $0, plugin: claude) } ?? .none,
            references: SkillPathReference.find(under: claude.configDir),
            appVersion: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String)
    }

    private func perform(_ action: (ClaudeSkillInstaller) throws -> Void) {
        guard let installer else { return }
        busy = true
        defer { busy = false }
        do {
            try action(installer)
            failure = nil
        } catch {
            failure = "\(error)"
        }
        refresh()
    }

    /// Finds `claude` and asks; a Mac without it gets the reason instead.
    private func askToInstall() {
        switch ClaudePluginInstall.plan(environment: ProcessInfo.processInfo.environment,
                                        home: FileManager.default.homeDirectoryForCurrentUser) {
        case .success(let plan):
            phase = .idle
            installPlan = plan
        case .failure(let why):
            phase = .failed(why.message)
        }
    }

    /// The confirmed install: Claude Code's installer, off the main thread
    /// (a clone takes seconds), then a fresh read of what it recorded.
    private func install(_ plan: ClaudePluginInstall.Plan) {
        phase = .installing
        let environment = ProcessInfo.processInfo.environment
        Task {
            let outcome = await Task.detached(priority: .userInitiated) {
                ClaudePluginInstall.run(plan, confirmed: true, environment: environment)
            }.value
            switch outcome {
            case .installed:         phase = .installed
            case .failed(let why):   phase = .failed(why.message)
            case .declined:          phase = .idle
            }
            refresh()
        }
    }

    private func removeCopy(_ confirmation: SkillMigration.Confirmation) {
        perform { try SkillMigration.removeCopy(confirmation, installer: $0, plugin: .forUser()) }
        if failure != nil {
            failure = "Nothing was removed: something changed since the question. Check the card and try again."
        }
    }

    private func copy(_ text: String) {
        #if canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
        copied = text
        // Long enough to register as feedback, short enough that the button
        // does not read as a permanent state.
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { if copied == text { copied = nil } }
    }

    private func reveal() {
        guard let status else { return }
        #if canImport(AppKit)
        NSWorkspace.shared.activateFileViewerSelecting([status.destination])
        #endif
    }
}

extension ClaudeSkillCard {
    /// Every state the card has, for `LiveRenderMode`'s `skill` page: this
    /// Mac's own state is on the `settings` page, and it is only ever one.
    static var renderStates: [(name: String, snapshot: Snapshot, phase: InstallPhase)] {
        let copyPath = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".claude/skills/pacer")
        let app = "0.9.13"
        func status(_ state: ClaudeSkillInstaller.State) -> ClaudeSkillInstaller.Status {
            .init(state: state, bundledVersion: "\(app) (1)", destination: copyPath)
        }
        let importLine = SkillPathReference(
            file: URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".claude/CLAUDE.md"), line: 12,
            text: "- **Pacing**: gate long runs with the pacer skill. @~/.claude/skills/pacer/pacing.md")
        let files = ["SKILL.md", "pace-guard.sh", "pacing.md", "planning.md", "reference.md"]
        let on = ClaudePlugin.State.installed(version: app, enabled: true)
        func snap(_ copy: ClaudeSkillInstaller.State, _ plugin: ClaudePlugin.State,
                  _ offer: SkillMigration.Offer = .none, refs: [SkillPathReference] = []) -> Snapshot {
            Snapshot(status: status(copy), plugin: plugin, offer: offer, references: refs, appVersion: app)
        }
        return [
            ("none", snap(.notInstalled, .notInstalled), .idle),
            ("installing", snap(.notInstalled, .notInstalled), .installing),
            ("install-failed", snap(.notInstalled, .notInstalled), .failed(ClaudePluginInstall.Failure.claudeNotFound.message)),
            ("copied", snap(.upToDate, .notInstalled, refs: [importLine]), .idle),
            ("plugin", snap(.notInstalled, on), .installed),
            ("plugin-update", snap(.notInstalled, .installed(version: "0.9.12", enabled: true)), .idle),
            ("plugin-off", snap(.notInstalled, .installed(version: app, enabled: false)), .idle),
            ("both", snap(.upToDate, on, .removeCopy(files: files)), .idle),
            ("both-blocked", snap(.upToDate, on, .blocked(references: [importLine]), refs: [importLine]), .idle),
            ("both-edited", snap(.modified(installed: "\(app) (1)"), on, .keepEdited), .idle),
        ]
    }
}

// MARK: - Command line

/// `pacer` on the PATH for a DMG install (#257). Homebrew's cask links it
/// itself; this card says so and steps aside. See `CommandLineToolInstaller`.
private struct CommandLineCard: View {
    @State private var state: CommandLineToolInstaller.State?
    @State private var failure: String?
    @State private var busy = false
    /// Read by value in `body`: the action waiting on the heads-up before
    /// macOS's password dialog.
    @State private var pending: Privileged?

    private enum Privileged: Identifiable {
        case install, remove
        var id: Self { self }
    }

    private let installer = CommandLineToolInstaller.bundled()

    var body: some View {
        PacerCard("Command line", content: {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 8) {
                    Circle().fill(dotColor).frame(width: 8, height: 8)
                    Text(statusText)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                if let failure {
                    Text(failure).font(.caption).foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }

                HStack(spacing: 8) {
                    Spacer(minLength: 8)
                    if state == .installed {
                        Button("Remove") { remove() }
                            .pacerDenseControl()
                            .disabled(busy)
                    }
                    if state == .notInstalled {
                        Button("Install") { install() }
                            .pacerDenseControl()
                            .keyboardShortcut(.defaultAction)
                            .disabled(busy)
                    }
                }
            }
        }, footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text(installer.needsPrivileges
                     ? "Puts `pacer` in /usr/local/bin so it runs in any terminal. Asks once for an administrator password."
                     : "Puts `pacer` in /usr/local/bin so it runs in any terminal.")
                Text("pacer report")
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
            }
        })
        .onAppear(perform: refresh)
        .onReceive(NotificationCenter.default.publisher(
            for: NSApplication.didBecomeActiveNotification)) { _ in refresh() }
        // macOS's dialog for a privileged script says it cannot verify the
        // script is free of malware, for any app that runs one (VS Code's
        // "Install 'code' command" included). Said here first, so it is
        // expected rather than alarming.
        .alert(pending == .remove ? "Remove pacer from /usr/local/bin?" : "Install pacer in /usr/local/bin?",
               isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
               presenting: pending) { action in
            Button("Continue") {
                switch action {
                case .install: run(installer.installScript, after: {})
                case .remove:  run(installer.uninstallScript, after: installer.removeUserLink)
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("macOS will ask for your administrator password and say it cannot verify the script. The script only adds or removes the link /usr/local/bin/pacer.")
        }
    }

    private var dotColor: Color {
        switch state {
        case .installed, .homebrew: return .green
        case .foreign:              return .red
        default:                    return .secondary
        }
    }

    private var statusText: String {
        switch state {
        case nil:                     return "Checking…"
        case .unavailable:            return "Not available in this build."
        case .notInstalled:           return "Not on your PATH."
        case .installed:              return "Installed · \(CommandLineToolInstaller.systemLinkPath)"
        case .homebrew(let path):     return "Installed by Homebrew · \(path)"
        case .foreign(let path):      return "Another pacer is at \(path). Pacer will not replace it."
        }
    }

    private func refresh() { state = installer.state() }

    /// No password when /usr/local/bin is already the user's; otherwise the
    /// heads-up, then macOS's dialog.
    private func install() {
        do {
            try installer.refreshUserLink()
            guard installer.needsPrivileges else {
                try installer.installWithoutPrivileges()
                failure = nil
                refresh()
                return
            }
        } catch {
            failure = "\(error)"
            refresh()
            return
        }
        pending = .install
    }

    private func remove() {
        guard installer.needsPrivileges else {
            do {
                try installer.uninstallWithoutPrivileges()
                installer.removeUserLink()
                failure = nil
            } catch {
                failure = "\(error)"
            }
            refresh()
            return
        }
        pending = .remove
    }

    /// The one privileged step, off the main thread: the password dialog can
    /// stay up for as long as the user likes, and the window must not freeze
    /// behind it.
    private func run(_ script: String, after: @escaping @Sendable () -> Void) {
        busy = true
        Task.detached(priority: .userInitiated) {
            let outcome = AdminShell.run(script, prompt: "Pacer wants to link pacer into /usr/local/bin.")
            if case .succeeded = outcome { after() }
            await MainActor.run {
                busy = false
                switch outcome {
                case .succeeded, .cancelled: failure = nil
                case .failed(let message):   failure = message
                }
                refresh()
            }
        }
    }
}

// (No "About" card here — App menu → "About Pacer" opens the native
// NSPanel with logo, version, and credits.)

// MARK: - App Group defaults changes

private extension View {
    /// Re-read what this view shows from the App Group defaults after each
    /// write to the store, off the main thread and coalesced, applying the
    /// answer on the main actor (AGENTS.md, "An observer of
    /// `UserDefaults.didChangeNotification`…", #505).
    ///
    /// The notification fires on every write to the store, the telemetry
    /// send budget's included, and on the writer's thread: reading keys there
    /// and setting `@State` from it was a read per write on whatever thread
    /// wrote, and a read back can be a `cfprefsd` round trip (PACER-1S).
    func onAppGroupDefaultsChange<Value: Sendable>(
        read: @escaping @Sendable () -> Value,
        apply: @escaping @MainActor (Value) -> Void
    ) -> some View {
        modifier(AppGroupDefaultsChange(read: read, apply: apply))
    }
}

private extension View {
    /// A Settings card's read of the store (#577): the first frame on the main
    /// thread, as the `@Query`s it replaces did, and every later one off it
    /// whenever `key` moves. `apply` gets each read still wanted
    /// (`SettingsReadKey.sameView`); a read that fails keeps what the card
    /// shows, which is always its own view's.
    ///
    /// The card builds `key` in its own `body` and keeps what `apply` hands it
    /// in its own `@State`, read in that `body`: this modifier holds only
    /// which read is shown, which nothing draws.
    func settingsRead(_ key: SettingsReadKey,
                      apply: @escaping @MainActor (SettingsReadData) -> Void) -> some View {
        modifier(SettingsReadModifier(key: key, apply: apply))
    }
}

private struct SettingsReadModifier: ViewModifier {
    let key: SettingsReadKey
    let apply: @MainActor (SettingsReadData) -> Void
    @Environment(\.modelContext) private var modelContext
    /// Which read is on screen (`DashboardReadLedger`). Never read in `body`.
    @State private var reads = DashboardReadLedger<SettingsReadKey>()

    func body(content: Content) -> some View {
        content
            .onAppear {
                guard reads.shown == nil, let ticket = reads.begin(key),
                      let read = key.loadNow(modelContext.container), reads.land(ticket) else { return }
                apply(read)
            }
            .task(id: key) {
                guard let ticket = reads.begin(key) else { return }
                guard let read = await key.load(modelContext.container), reads.land(ticket) else { return }
                apply(read)
            }
    }
}

private struct AppGroupDefaultsChange<Value: Sendable>: ViewModifier {
    let read: @Sendable () -> Value
    let apply: @MainActor (Value) -> Void
    @State private var coalesced: CoalescedRead<Value>?

    func body(content: Content) -> some View {
        content
            .onAppear {
                if coalesced == nil { coalesced = CoalescedRead(read: read, apply: apply) }
            }
            // `receive(on:)` hops without making the writer wait for main.
            .onReceive(NotificationCenter.default
                .publisher(for: UserDefaults.didChangeNotification, object: PacerSettings.store)
                .receive(on: DispatchQueue.main)) { _ in
                    MainThreadTrail.mark("defaults change")
                    coalesced?.request()
                }
    }
}
