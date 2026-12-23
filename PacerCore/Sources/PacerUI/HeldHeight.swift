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
/// `PacerCard` takes the height into its own frame, so its background is whole and only its
/// content fills in. Nothing changes where no height was kept, or at another width: the window was
/// resized since, and an old height there would be a jump of its own.
public extension View {
    func holdsHeight(_ name: String, while holding: Bool, heights: CardHeights = .shared) -> some View {
        modifier(HeldCardHeight(name: name, holding: holding, heights: heights))
    }
}

struct HeldCardHeight: ViewModifier {
    let name: String
    let holding: Bool
    let heights: CardHeights
    /// Unknown until the first layout, when the kept height is taken as it is: the window is
    /// mostly as wide as it was. A width that turns out to be another drops it.
    @State private var width: CGFloat?

    func body(content: Content) -> some View {
        let held = holding ? heights.height(of: name, width: width) : nil
        content
            .environment(\.pacerCardHeldHeight, held)
            .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                if width == nil { heights.noteFirstLayout(of: name, size: size, holding: holding) }
                width = size.width
                if !holding { heights.keep(size.height, of: name, width: size.width) }
            }
    }
}

/// The last height of each card that holds one, by name, with the width it had then. In the app's
/// own defaults, which no view and no observer watches, so a write redraws nothing.
@MainActor
public final class CardHeights {
    public static let shared = CardHeights(store: PacerPreferences.privateStore)

    static let key = "pacer.ui.cardHeights"
    private let store: UserDefaults
    private var kept: [String: [Double]]
    private var saving: Task<Void, Never>?

    init(store: UserDefaults) {
        self.store = store
        kept = store.dictionary(forKey: Self.key) as? [String: [Double]] ?? [:]
    }

    func height(of name: String, width: CGFloat?) -> CGFloat? {
        guard let pair = kept[name], pair.count == 2 else { return nil }
        if let width, abs(pair[0] - width) >= 1 { return nil }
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

    /// Says once for each card of a run what it was first laid out at, against what was kept. On
    /// 2026-12-23 five cards still grew at a launch with their heights kept at the width the window
    /// had (866 points), which the tests, at one width from the start, cannot show: this says
    /// whether the kept height was missing, dropped for another width, or not waited at at all.
    func noteFirstLayout(of name: String, size: CGSize, holding: Bool) {
        guard told.insert(name).inserted else { return }
        func points(_ value: Double) -> String { SafeInt.text(value, rounding: .toNearestOrAwayFromZero) }
        let pair = kept[name].flatMap { $0.count == 2 ? $0 : nil }
        let keptText = pair.map { "\(points($0[0]))×\(points($0[1]))" } ?? "nothing"
        let atThisWidth = pair.map { abs($0[0] - size.width) < 1 } ?? false
        let state = !holding ? "with its answer" : atThisWidth ? "waiting, held" : "waiting, not held"
        Log.write("HeldHeight", "\(name) first laid out \(points(size.width))×\(points(size.height)), \(state); kept \(keptText)")
    }

    func save() {
        saving?.cancel()
        saving = nil
        store.set(kept, forKey: Self.key)
    }
}

private struct PacerCardHeldHeightKey: EnvironmentKey {
    static let defaultValue: CGFloat? = nil
}

extension EnvironmentValues {
    /// The height a `PacerCard` keeps while it waits (`holdsHeight`). Only for the card it is set
    /// on: a card inside it starts without one.
    var pacerCardHeldHeight: CGFloat? {
        get { self[PacerCardHeldHeightKey.self] }
        set { self[PacerCardHeldHeightKey.self] = newValue }
    }
}
