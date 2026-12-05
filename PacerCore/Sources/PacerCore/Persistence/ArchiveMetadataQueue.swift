import Foundation
import Synchronization

/// Hands the transcript metadata a scan read (#275) to the raw archive's
/// writer, in memory.
///
/// The scan reads these rows from transcript lines; the store keeps none of
/// them, so unlike a turn there is nothing for `ArchiveSync` to pull from the
/// store. The scan enqueues each cycle's rows here, and `ArchiveSync`'s next
/// pass drains them into the archive, which keeps one row per identity
/// whatever arrives twice (`RawArchive.appendMetadata`). A full scan through
/// the bulk importer stages its rows on disk instead (`ArchiveImporter`) and
/// hands only its agents over this way.
///
/// **What it can't carry across.** It is memory: rows read in a cycle that a
/// crash or a quit ends before the next archive pass are not archived until
/// a full scan reads their lines again, as the #543 observations of a turn
/// stored but not yet archived are archived NULL. The cursors have moved past
/// those lines.
///
/// **Bounded.** Past `capacity` rows (cycles piling up with no archive pass
/// to drain them) the earliest batches go first, whole, and the drop is
/// logged. One batch larger than that (a full scan through the line parser
/// on a large tree) is kept: the scan held it already. In steady state a pass
/// drains it every cycle that stored a turn, and a disabled archive drains
/// and drops it.
public final class ArchiveMetadataQueue: Sendable {

    /// The app's one queue: the scan fills it, `ArchiveSync` drains it.
    /// Tests make their own.
    public static let shared = ArchiveMetadataQueue()

    public let capacity: Int

    private struct State {
        var batches: [TranscriptMetadata] = []
        var count = 0
        var dropped = 0
    }

    private let state = Mutex(State())

    public init(capacity: Int = 250_000) {
        self.capacity = capacity
    }

    public func enqueue(_ batch: TranscriptMetadata) {
        guard !batch.isEmpty else { return }
        let capacity = self.capacity
        let dropped: Int = state.withLock { s in
            s.batches.append(batch)
            s.count += batch.count
            var dropped = 0
            while s.count > capacity, s.batches.count > 1 {
                let oldest = s.batches.removeFirst()
                s.count -= oldest.count
                dropped += oldest.count
            }
            s.dropped += dropped
            return dropped
        }
        if dropped > 0 {
            Log.write("ArchiveMetadata", "queue over \(capacity) rows: dropped \(dropped) unarchived")
        }
    }

    /// Everything queued, in the order it was read; the queue is left empty.
    public func drain() -> TranscriptMetadata {
        let batches: [TranscriptMetadata] = state.withLock { s in
            defer { s.batches = []; s.count = 0 }
            return s.batches
        }
        guard batches.count > 1 else { return batches.first ?? TranscriptMetadata() }
        var out = TranscriptMetadata()
        for batch in batches { out.append(batch) }
        return out
    }

    public var count: Int { state.withLock { $0.count } }
}
