import AppKit
import Observation
import PacerCore
import PacerUI
import SwiftUI

/// Pacer's place in the menu bar: what stands there (`MenuBarLabel`), and the menu that drops
/// from it, which is `MenuDropdown` above a few plain items.
///
/// An `NSStatusItem` of our own rather than SwiftUI's `MenuBarExtra`, which gives no way to size
/// the label, to tell when the menu opens, or to mix a view with real menu items.
@MainActor
final class StatusItem: NSObject, NSMenuDelegate {
    struct Actions {
        let openPacer: () -> Void
        let openSettings: () -> Void
    }

    private let actions: Actions
    private(set) var item: NSStatusItem?
    /// Kept: the menu holds the view and not its controller.
    private(set) var dropdown: NSViewController?
    private let versionLine = NSMenuItem()
    private let updateLine = NSMenuItem()

    init(actions: Actions) { self.actions = actions }

    /// There while any chip is chosen in Settings, from now on.
    func follow() {
        let chips = withObservationTracking {
            MenuBarLabelSettings.shared.values.chips
        } onChange: { [weak self] in
            Task { @MainActor in self?.follow() }
        }
        // Not `MenuBarChipItem.parseList`: of nothing it makes the usual chips.
        if chips.split(separator: ",").isEmpty { hide() } else { show() }
    }

    func show() {
        guard item == nil else { return }
        let item = NSStatusBar.system.statusItem(withLength: 30)
        // Or macOS 26 forgets where it was dragged to, each time that it is made again.
        item.autosaveName = "com.ericandrechek.pacer.status"
        guard let button = item.button else { return }

        // Weak, as the item owns the button, which owns the label, which keeps this.
        let label = LabelHost(rootView: MenuBarLabel { [weak item] text in item?.button?.toolTip = text })
        // `variableLength` measures an image and a title, and a view is neither.
        label.tellWidth = { [weak item] width in item?.length = max(20, ceil(width)) }
        label.translatesAutoresizingMaskIntoConstraints = false
        button.addSubview(label)
        NSLayoutConstraint.activate([
            label.leadingAnchor.constraint(equalTo: button.leadingAnchor),
            label.trailingAnchor.constraint(equalTo: button.trailingAnchor),
            label.topAnchor.constraint(equalTo: button.topAnchor),
            label.bottomAnchor.constraint(equalTo: button.bottomAnchor),
        ])
        item.menu = makeMenu()
        self.item = item
    }

    func hide() {
        if let item { NSStatusBar.system.removeStatusItem(item) }
        item = nil
        dropdown = nil
    }

    // MARK: - The menu

    private func makeMenu() -> NSMenu {
        let menu = NSMenu()
        menu.delegate = self
        // Or the view's item, which does nothing, would be drawn dim.
        menu.autoenablesItems = false

        let dropdown = NSHostingController(rootView: MenuDropdown(isInMenu: true))
        let content = NSMenuItem()
        content.view = dropdown.view
        self.dropdown = dropdown
        fit()
        menu.addItem(content)
        menu.addItem(.separator())

        // The actions are called `menu…` because macOS puts a symbol of its own beside an item whose
        // action has a name that it knows, as `openSettings` a gear, which indents all the others.
        // No item here has one.
        func add(_ title: String, _ action: Selector, key: String = "") {
            let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
            item.target = self
            menu.addItem(item)
        }
        add("Open Pacer", #selector(menuOpenPacer))
        add("Settings…", #selector(menuOpenSettings), key: ",")
        add(FeedbackCopy.menuItem, #selector(menuSendFeedback))
        menu.addItem(.separator())
        versionLine.isEnabled = false
        updateLine.target = self
        updateLine.action = #selector(menuInstallUpdate)
        refreshVersion()
        for line in [versionLine, updateLine] {
            line.menu?.removeItem(line)
            menu.addItem(line)
        }
        add("Quit Pacer", #selector(menuQuit), key: "q")
        return menu
    }

    /// The menu takes the size that the view has when it opens.
    private func fit() {
        guard let view = dropdown?.view else { return }
        view.layoutSubtreeIfNeeded()
        let size = NSSize(width: MenuDropdown.width, height: view.fittingSize.height)
        if view.frame.size != size { view.frame = NSRect(origin: .zero, size: size) }
    }

    /// Which Pacer this is, and the update that waits, if one does.
    private func refreshVersion() {
        let status = UpdateStatus.shared
        versionLine.title = status.version.title
        let offer = UpdateCopy.menuInstallTitle(for: status.state)
        updateLine.title = offer ?? ""
        updateLine.isHidden = offer == nil
        updateLine.isEnabled = !status.state.isInstalling
    }

    func menuWillOpen(_ menu: NSMenu) {
        MainThreadTrail.mark("menu open")
        // Whoever opens it can see, should the notice that a display woke have been missed.
        ViewRefreshGate.shared.someoneIsLooking()
        StatusMenuOpening.shared.willOpen()
        AppPresenceTracker.shared.menu(open: true)
        TelemetryCounters.add("ui.menu.open")
        Analytics.capture(.menubarOpened())
        refreshVersion()
        fit()
    }

    func menuDidClose(_ menu: NSMenu) {
        StatusMenuOpening.shared.didClose()
        AppPresenceTracker.shared.menu(open: false)
    }

    @objc private func menuOpenPacer() {
        TelemetryCounters.add("ui.menu.item.open_pacer")
        Analytics.capture(.menubarItemClicked(.openPacer))
        actions.openPacer()
    }

    @objc private func menuOpenSettings() {
        TelemetryCounters.add("ui.menu.item.settings")
        Analytics.capture(.menubarItemClicked(.settings))
        actions.openSettings()
    }

    @objc private func menuSendFeedback() {
        TelemetryCounters.add("ui.menu.item.report_problem")
        Analytics.capture(.menubarItemClicked(.reportProblem))
        FeedbackWindow.shared.show(from: .statusMenu)
    }

    @objc private func menuInstallUpdate() {
        TelemetryCounters.add("ui.menu.item.install_update")
        Analytics.capture(.menubarItemClicked(.installUpdate))
        UpdateStatus.shared.installNow()
    }

    @objc private func menuQuit() {
        Analytics.capture(.menubarItemClicked(.quit))
        // lint:allow terminate-call an NSMenu action, called from event handling
        NSApp.terminate(nil)
    }
}

/// Says how wide the label is whenever AppKit measures it again.
private final class LabelHost: NSHostingView<MenuBarLabel> {
    var tellWidth: ((CGFloat) -> Void)?
    private var told: CGFloat = 0

    override var intrinsicContentSize: NSSize {
        MainThreadTrail.mark("status item layout")
        let size = super.intrinsicContentSize
        // -1 while it is not laid out yet.
        if size.width > 0, abs(size.width - told) > 0.5 {
            told = size.width
            // Not now: this is asked for in the middle of a layout.
            DispatchQueue.main.async { [tellWidth] in tellWidth?(size.width) }
        }
        return size
    }
}
