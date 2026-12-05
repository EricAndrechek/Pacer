import Foundation

/// Everything History's scoped read is built from: the view it is for, plus
/// every write that changes its answer. History keys its `.task(id:)` on it.
///
/// With All selected the collection id is empty and nothing else is filled
/// in, so the key holds still: a scan cycle does not re-run the page.
public struct CollectionHistoryReadKey: Hashable, Sendable {
    /// The collection, account and window the read covers.
    public var view: CollectionHistoryData.Key
    /// `SampleWriteSignal.dashboardGeneration`: a scan wrote rollups.
    public var writes: UInt64
    /// `SampleWriteSignal.attributionDashboardGeneration`: a merge moved rows
    /// between projects without writing a sample.
    public var attributions: UInt64
    /// `CollectionsWriteSignal.generation`: an edit to a collection, whose
    /// members and rules decide its projects (#577; was a fingerprint of every
    /// collection, built from a `@Query` that re-ran on every save).
    public var collections: UInt64

    public init(view: CollectionHistoryData.Key, writes: UInt64 = 0, attributions: UInt64 = 0,
                collections: UInt64 = 0) {
        self.view = view
        self.writes = writes
        self.attributions = attributions
        self.collections = collections
    }

    /// All: the account rollups, which History reads on a key of their own
    /// (`HistoryReadKey`).
    public var isAll: Bool { view.collectionId.isEmpty }

    /// The same collection, account and window. A read at an older write is
    /// older data for this view, not another view's data.
    public func sameView(as other: CollectionHistoryReadKey) -> Bool { view == other.view }
}

/// What History's cards are drawn from while the collection lens moves.
///
/// **Why.** Picking a collection used to swap every card for a spinner until
/// its read landed, then build the cards again: the page collapsed to one
/// spinner and grew back on every switch, and a scan landing mid-read
/// cancelled the read and kept the spinner up longer. Now what is on screen
/// stays until the new read lands, and the same cards take the new rows in
/// place (AGENTS.md, "Identity"). Only a page that has drawn nothing yet shows
/// the placeholder.
///
/// A plain value in the view's `@State`, read in `body`, and assigned only
/// when what the cards draw changes; `CollectionHistoryReads` decides that.
public enum CollectionHistoryShown: Sendable {
    /// The page has drawn nothing yet. `kept` is the last collection read an
    /// earlier visit drew, drawn again only for the view it was read for:
    /// coming back to the tab then opens on it while a fresh read runs,
    /// rather than on the placeholder.
    case fresh(kept: CollectionHistoryData?)
    /// The account rollups (All).
    case all
    /// A collection's read: the selected collection's, or while its read is in
    /// flight, the one drawn before.
    case collection(CollectionHistoryData)

    /// What the cards draw.
    public enum Drawn: Sendable {
        /// Nothing yet: the first read of a page opened on a collection.
        case placeholder
        /// The account rollups.
        case all
        /// This read's rows.
        case collection(CollectionHistoryData)

        /// The read the cards draw from; nil for All and the placeholder.
        public var collection: CollectionHistoryData? {
            if case .collection(let data) = self { return data }
            return nil
        }
    }

    /// What to draw with `selected` picked. All draws at once: its rows are
    /// the account rollups' read, kept current whatever is picked
    /// (`HistoryReadKey`), with nothing to wait for. A collection draws
    /// its read once it lands, and until then whatever was drawn before (All
    /// or the previous collection), never an empty page.
    public func drawn(selected: CollectionHistoryData.Key) -> Drawn {
        if selected.collectionId.isEmpty { return .all }
        switch self {
        case .fresh(let kept):
            guard let kept, kept.key == selected else { return .placeholder }
            return .collection(kept)
        case .all:
            return .all
        case .collection(let data):
            return .collection(data)
        }
    }

    /// A fresh page that has drawn All or its kept read for `view`, recorded
    /// as drawn: the state to assign as `view`'s read starts, or nil when
    /// there is nothing to record. Without it, a switch made before the first
    /// read landed would find the page still "fresh" and drop the kept read
    /// it had on screen for the placeholder.
    public func recordingDrawn(_ view: CollectionHistoryData.Key) -> CollectionHistoryShown? {
        guard case .fresh = self else { return nil }
        switch drawn(selected: view) {
        case .all: return .all
        case .collection(let data): return .collection(data)
        case .placeholder: return nil
        }
    }

    public var isAll: Bool {
        if case .all = self { return true }
        return false
    }
}

/// Which of History's reads reach the cards: the newest that landed, for the
/// view still selected (`DashboardReadLedger`'s rules).
///
/// - A scan landing mid-read moves the key and cancels the task, but the read
///   it started still lands: a read is older data for the same view, not
///   wrong data, and during a burst of scans dropping it kept the page from
///   ever updating.
/// - A read for a collection, account or window left behind is dropped: it
///   would draw one collection's rows under another's chip.
/// - All lands at once (it reads nothing), which is what drops a collection
///   read still in flight when the lens goes back to All.
///
/// Kept in the view's `@State` and never read in `body`, so a read starting
/// redraws nothing.
public struct CollectionHistoryReads: Sendable {
    public typealias Ticket = DashboardReadLedger<CollectionHistoryReadKey>.Ticket

    private var ledger = DashboardReadLedger<CollectionHistoryReadKey>()

    public init() {}

    /// Ask for `key`. Nil when it is already what the cards draw.
    public mutating func begin(_ key: CollectionHistoryReadKey) -> Ticket? {
        ledger.begin(key)
    }

    /// `ticket`'s read came back with `data` (nil for All, which reads
    /// nothing). Returns what the cards draw from now on, or nil to leave
    /// `shown` as it is: the read was dropped, or All is already drawn.
    public mutating func land(
        _ ticket: Ticket, _ data: CollectionHistoryData?, over shown: CollectionHistoryShown
    ) -> CollectionHistoryShown? {
        guard ledger.land(ticket, sameView: { $0.sameView(as: $1) }) else { return nil }
        if ticket.key.isAll { return shown.isAll ? nil : .all }
        return data.map { .collection($0) }
    }
}
