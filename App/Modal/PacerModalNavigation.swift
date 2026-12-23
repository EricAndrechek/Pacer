import PacerCore
import PacerUI
import SwiftUI

/// The detail that opens over a page (a day, a project, a session), and the way from one to the next.
///
/// There is one modal with a stack in it, not a modal over a modal: those nest without end, and Esc
/// closed all of them at once. The stack is our own because `NavigationStack` inside an overlay hands
/// its push to the window's `NavigationSplitView`: the modal went away and the detail opened in the
/// window (macOS 15).
///
/// A detail view wraps itself in `PacerModalContent`, whose bar has the way back, the title and the
/// cross. `⌘[`, `⌘←` and a swipe with two fingers go back one; Esc and `⌘W` close it all.
///
/// Another detail: a case here, its view in `PacerModalRouter`, and then from anywhere
/// `@Environment(\.pacerModalPush) var push; push(.yourCase(…))`.

// MARK: - Destination

enum PacerModalDestination: Hashable, Identifiable {
    /// `2026-12-18`.
    case day(String)
    /// `range` is what the page it was opened from shows.
    case project(id: String, name: String, range: TimeRange)
    /// With the name of its project, which the page has and which stands in the title at once.
    case session(id: String, project: String)
    /// Every way of saying where a limit ends at its reset, beside the one the dashboard shows:
    /// 0.9's "Compare models", opened from the limit's forecast chip. `account` is nil where nobody
    /// knows whose the limit is.
    case projection(account: String?, window: String)

    var id: String {
        switch self {
        case .day(let day): "day:\(day)"
        case .project(let id, _, _): "project:\(id)"
        case .session(let id, _): "session:\(id)"
        case .projection(let account, let window): "projection:\(account ?? "")|\(window)"
        }
    }

    /// Which kind it is, for counting what is used, and never of what.
    var analyticsDetail: AnalyticsEvent.Detail {
        switch self {
        case .day: .day
        case .project: .project
        case .session: .session
        case .projection: .projection
        }
    }
}

// MARK: - Push action (environment)

/// Closure-shaped value plumbed through the environment so drill-down
/// views can append to the parent's stack without owning the stack
/// themselves. Mirrors SwiftUI's own `DismissAction` shape.
///
/// `@unchecked Sendable` is correct here: the closure is constructed
/// on MainActor (inside `PacerModalNavigationModifier.body`) and only
/// ever called from MainActor view code that pulled this action out of
/// the environment. Every read and write of the underlying stack runs
/// MainActor-isolated; the unchecked annotation only suppresses Swift
/// 6's inability to infer closure Sendability automatically.
struct PacerModalPushAction: @unchecked Sendable {
    fileprivate let push: (PacerModalDestination) -> Void
    func callAsFunction(_ destination: PacerModalDestination) {
        push(destination)
    }
}

private struct PacerModalPushKey: EnvironmentKey {
    static let defaultValue = PacerModalPushAction { _ in }
}

extension EnvironmentValues {
    /// Push another destination onto the modal stack. Returns a no-op
    /// outside a modal context, so a stray call from an out-of-modal
    /// view is harmless.
    var pacerModalPush: PacerModalPushAction {
        get { self[PacerModalPushKey.self] }
        set { self[PacerModalPushKey.self] = newValue }
    }
}

// MARK: - Back action (environment)

/// Pop-one-level action. The chrome reads this to decide whether to
/// render a back chevron; detail views generally don't touch it
/// directly. Optional in the public API — `nil` means "no parent" (the
/// view is the modal's root).
///
/// `@unchecked Sendable` carries the same justification as
/// `PacerModalPushAction`: the closure is created and invoked only on
/// MainActor.
struct PacerModalBackAction: @unchecked Sendable {
    fileprivate let pop: () -> Void
    func callAsFunction() { pop() }
}

private struct PacerModalBackKey: EnvironmentKey {
    static let defaultValue: PacerModalBackAction? = nil
}

extension EnvironmentValues {
    /// `nil` when the current modal view has nothing to go back to.
    /// Non-nil when there's at least one entry deeper than this view
    /// in the navigation stack; calling it pops one level.
    var pacerModalBack: PacerModalBackAction? {
        get { self[PacerModalBackKey.self] }
        set { self[PacerModalBackKey.self] = newValue }
    }
}

// MARK: - Router

/// A destination's view. Each asks for the account that the window shows, as the page it was opened
/// from does.
private struct PacerModalRouter: View {
    let destination: PacerModalDestination

    var body: some View {
        switch destination {
        case .day(let day): DayDetailView(day: day)
        case .project(let id, let name, let range): ProjectDetailView(id: id, name: name, range: range)
        case .session(let id, let project): SessionDetailView(id: id, project: project)
        case .projection(let account, let window): ForecastCompareView(account: account, window: window)
        }
    }
}

// MARK: - Modifier

extension View {
    /// Attach the unified modal navigation surface to a page. The
    /// page owns the root destination; `PacerModalStackHost` owns the
    /// drill-down stack and the push/back environment values.
    ///
    /// `presented` is the page's own `@State` value, passed separately from
    /// the binding on purpose: `.pacerModalNavigation(modalRoot, root: $modalRoot)`.
    /// A click that set the state did not open the modal until something
    /// unrelated redrew the page (seconds, or 45 s once the app stopped
    /// redrawing on every scan) — nothing that re-renders on a change read
    /// it. Reading it through the binding, in here or in the modifier, was
    /// tried and did not help; the page reading its own `@State` in its body
    /// did. So the page reads it and hands the value in.
    func pacerModalNavigation(
        _ presented: PacerModalDestination?,
        root: Binding<PacerModalDestination?>
    ) -> some View {
        modifier(PacerModalNavigationModifier(root: root, presented: presented))
    }
}

private struct PacerModalNavigationModifier: ViewModifier {
    @Binding var root: PacerModalDestination?
    /// `root`'s value as the page saw it — the input that makes this modifier
    /// re-run when a click sets or clears it.
    let presented: PacerModalDestination?

    func body(content: Content) -> some View {
        content
            .dismissibleModal(item: $root) { rootDest in
                // One stack per presentation: `.id` gives a new root a fresh
                // host, and closing the modal discards it, so there is no
                // stack to reset.
                PacerModalStackHost(root: rootDest)
                    .id(rootDest.id)
            }
            .onChange(of: presented == nil) { _, isNil in
                // With `Click` and `Navigation`, says whether a click that
                // "did nothing" opened the modal and something closed it.
                Log.write("Modal", isNil ? "closed" : "opened")
                if let presented {
                    TelemetryCounters.add("ui.modal.\(presented.analyticsDetail.rawValue)")
                    Analytics.capture(.detailOpened(presented.analyticsDetail))
                }
            }
    }
}

/// The drill-down stack of one open modal, and the destination on top of it.
///
/// A `View` that owns its stack as `@State` and reads it in its own `body`, on
/// purpose. It used to be `@State` on the modifier above, read only inside the
/// content closure `dismissibleModal` calls — the same shape as the page-level
/// bug in `pacerModalNavigation`, where a write re-rendered nothing until an
/// unrelated redraw. A push (day → project) or Back could keep showing the old
/// screen. State a view owns and reads in its own body is the pattern that
/// reliably re-renders (AGENTS.md, "SwiftUI state and data flow").
private struct PacerModalStackHost: View {
    let root: PacerModalDestination
    /// Manual stack — only one detail view exists in the hierarchy at a time,
    /// and there's no inner NavigationStack to fight with the outer
    /// NavigationSplitView.
    @State private var stack: [PacerModalDestination] = []

    var body: some View {
        let current = stack.last ?? root
        let canGoBack = !stack.isEmpty
        // `id(current.id)` gives each destination a subtree of its own. Without it one project's
        // answer would stand there, dimmed, under the name of the next.
        PacerModalRouter(destination: current)
            .id(current.id)
            .environment(
                \.pacerModalPush,
                PacerModalPushAction { dest in
                    Log.write("Navigation", "modal push")
                    Analytics.capture(.detailOpened(dest.analyticsDetail, pushed: true))
                    stack.append(dest)
                }
            )
            .environment(
                \.pacerModalBack,
                canGoBack ? PacerModalBackAction(pop: pop) : nil
            )
            // Native back keyboard shortcuts mirror Safari / Finder. Hidden
            // Buttons attached as backgrounds — .keyboardShortcut binds to a
            // single view, so we stack one per shortcut. `.disabled` gates them
            // when there's nothing to pop so the shortcut falls through to
            // whatever else might handle it.
            .background {
                Button("Back") { pop() }
                    .keyboardShortcut("[", modifiers: .command)
                    .opacity(0)
                    .frame(width: 0, height: 0)
                    .disabled(!canGoBack)
            }
            .background {
                Button("Back") { pop() }
                    .keyboardShortcut(.leftArrow, modifiers: .command)
                    .opacity(0)
                    .frame(width: 0, height: 0)
                    .disabled(!canGoBack)
            }
            // Two-finger trackpad swipe-back. Installs a window-scoped NSEvent
            // monitor while the modal is on-screen and the stack is non-empty.
            .background {
                SwipeBackGestureHost(canGoBack: canGoBack, onBack: pop)
            }
    }

    private func pop() {
        guard !stack.isEmpty else { return }
        Log.write("Navigation", "modal back")
        stack.removeLast()
    }
}
