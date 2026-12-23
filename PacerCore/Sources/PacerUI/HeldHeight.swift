import PacerCore
import SwiftUI

/// While a card has nothing to draw yet, as in the moment after a launch before the daemon has
/// answered, it keeps the height it last had at this width. Then nothing below it moves when the
/// answer comes.
///
/// Before this, six Dashboard cards were drawn at the height of their title and grew by 29 to 160
/// points within the first second of every launch (the app's log, 2026-12-20 to 12-22): Pacer 0.9
/// read its store before the first frame, and the daemon cannot be asked that early. A page built
/// again while the app runs has its last answers at once (`LastAnswers` in PacerFeed); this is for
/// the first one of a run, so the heights are kept between runs.
///
/// `PacerCard` takes the height as its least, so its background is whole and only its content
/// fills in. It holds at any width. A window's first layout comes at a passing width (146 points
/// for cards kept at 866 on 2026-12-23), and a height held only at the width it was kept at was
/// dropped right then: five cards still fell to their titles and grew. One kept at another width,
/// after the window was resized between runs, is still nearer than a title.
public extension View {
    func holdsHeight(_ name: String, while holding: Bool, heights: CardHeights = .shared) -> some View {
        modifier(HeldCardHeight(name: name, holding: holding, heights: heights))
    }
}

struct HeldCardHeight: ViewModifier {
    let name: String
    let holding: Bool
    let heights: CardHeights

    func body(content: Content) -> some View {
        let held = holding ? heights.height(of: name) : nil
        content
            .environment(\.pacerCardHeldHeight, held)
            .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                heights.noteFirstLayout(of: name, size: size, holding: holding)
                if !holding { heights.keep(size.height, of: name, width: size.width) }
            }
    }
}

/// The last height of each card that holds one, by name, with the width it had then (only told,
/// in the log line of its first layout). In the app's
/// own defaults, which no view and no observer watches, so a write redraws nothing.
@MainActor
public final class CardHeights {
    /// A picture run (`make render-live`) is the same app, with the same defaults, drawing other
    /// pages at other widths, often on an invented history: it waits at what the app kept, and
    /// keeps nothing for it. Once it did, the next launch held the pace card at the picture's 1108
    /// points where the person's has 1660, and it grew by a third under them.
    public static let shared = CardHeights(store: PacerPreferences.privateStore, saves: !LaunchMode.isDiagnosticRun)

    static let key = "pacer.ui.cardHeights"
    private let store: UserDefaults
    private let saves: Bool
    private var kept: [String: [Double]]
    private var saving: Task<Void, Never>?

    init(store: UserDefaults, saves: Bool = true) {
        self.store = store
        self.saves = saves
        kept = store.dictionary(forKey: Self.key) as? [String: [Double]] ?? [:]
    }

    func height(of name: String) -> CGFloat? {
        guard let pair = kept[name], pair.count == 2 else { return nil }
        return pair[1]
    }

    func keep(_ height: CGFloat, of name: String, width: CGFloat) {
        guard height > 0, width > 0 else { return }
        if let pair = kept[name], pair.count == 2, abs(pair[0] - width) < 1, abs(pair[1] - height) < 1 { return }
        kept[name] = [width, height]
        // A window being resized changes every card's height on every frame: written once it rests.
        saving?.cancel()
        saving = Task { [weak self] in
            try? await Task.sleep(for: .seconds(2))
            guard !Task.isCancelled else { return }
            self?.save()
        }
    }

    /// The cards whose first layout of this run was told: each once, however often the page is
    /// built again.
    private var told: Set<String> = []

    /// Says once for each card of a run what it was first laid out at, against what was kept: what
    /// the tests, laid out at one width from the start, cannot show of a real window. It found the
    /// passing first width above.
    func noteFirstLayout(of name: String, size: CGSize, holding: Bool) {
        guard told.insert(name).inserted else { return }
        func points(_ value: Double) -> String { SafeInt.text(value, rounding: .toNearestOrAwayFromZero) }
        let pair = kept[name].flatMap { $0.count == 2 ? $0 : nil }
        let keptText = pair.map { "\(points($0[0]))×\(points($0[1]))" } ?? "nothing"
        let state = !holding ? "with its answer" : pair == nil ? "waiting, nothing kept" : "waiting, held"
        Log.write("HeldHeight", "\(name) first laid out \(points(size.width))×\(points(size.height)), \(state); kept \(keptText)")
    }

    func save() {
        saving?.cancel()
        saving = nil
        guard saves else { return }
        store.set(kept, forKey: Self.key)
    }
}

private struct PacerCardHeldHeightKey: EnvironmentKey {
    static let defaultValue: CGFloat? = nil
}

public extension EnvironmentValues {
    /// The height a `PacerCard` keeps while it waits (`holdsHeight`), or a surface of the app's own
    /// that reads it as the card does: as its least, and nil again for what is inside it. Only for
    /// the card it is set on: a card inside it starts without one.
    var pacerCardHeldHeight: CGFloat? {
        get { self[PacerCardHeldHeightKey.self] }
        set { self[PacerCardHeldHeightKey.self] = newValue }
    }
}
