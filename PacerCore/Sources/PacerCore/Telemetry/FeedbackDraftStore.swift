import Foundation

/// The Send Feedback window's unsent form (message, email, kind, attached
/// files and the window-picture choice), kept so a restart, a crash or a stray
/// close never costs someone what they set up.
///
/// Attached files are kept as their paths and read again on restore (the app
/// is not sandboxed); one that has moved or been deleted is dropped and counted
/// in `droppedFileCount`. The window picture is only a choice: it is drawn from
/// the live dashboard at the click, so there is no image to keep.
///
/// Local only: nothing here is read by telemetry, and nothing leaves the Mac
/// unless the person clicks Send (`FeedbackSubmission`). Lives in
/// `PacerPreferences.privateStore`, not the App Group store: only the app
/// writes it, and a write there must not re-run every `@AppStorage` view
/// (AGENTS.md, "`@AppStorage` re-runs its view on every write to its store").
///
/// Writes are debounced, because the editor reports every keystroke and a
/// long message is thousands of them; `flush()` writes at once for the
/// moments that cannot wait (window close, quit).
@MainActor
public final class FeedbackDraftStore {
    public static let messageKey = "feedback.draft.message"
    public static let emailKey = "feedback.draft.email"
    public static let kindKey = "feedback.draft.kind"
    public static let filesKey = "feedback.draft.files"
    public static let includeWindowKey = "feedback.draft.includeWindow"

    /// Everything the form holds that is worth keeping.
    public struct Snapshot: Equatable, Sendable {
        public var message: String
        public var email: String
        public var kind: FeedbackKind
        public var files: [URL]
        public var includeWindow: Bool

        public init(message: String = "", email: String = "", kind: FeedbackKind = .idea,
                    files: [URL] = [], includeWindow: Bool = false) {
            self.message = message
            self.email = email
            self.kind = kind
            self.files = files
            self.includeWindow = includeWindow
        }

        /// The kind alone is not a draft: it always has one.
        var isEmpty: Bool {
            message.isEmpty && email.isEmpty && files.isEmpty && !includeWindow
        }

        /// The form for the next report in the same window (#596). Who is
        /// writing and the kind stay: someone sending several mostly sends
        /// the same sort of thing, and a second problem must not go as an
        /// idea. The report itself goes, its files with it, and so does the
        /// window picture: it shows costs and project names, so each report
        /// asks for it again.
        public var forAnother: Snapshot { Snapshot(email: email, kind: kind) }
    }

    private let store: UserDefaults
    private let debounce: Duration
    private var pending: Snapshot?
    private var timer: Task<Void, Never>?
    /// The email Send Another carried into the form on screen (#596). With
    /// nothing typed or attached beside it, it is not a draft: it was written
    /// for the report already sent.
    private var carriedEmail: String?

    /// What was saved before this instance, for the window to prefill.
    public let restoredMessage: String
    public let restoredEmail: String
    public let restoredKind: FeedbackKind
    /// Saved files that still exist, in the order they were attached.
    public let restoredFiles: [URL]
    /// Saved files that were gone or moved, so the window can say so.
    public let droppedFileCount: Int
    public let restoredIncludeWindow: Bool
    /// How many times the store was written; the debounce's test hook.
    public private(set) var writeCount = 0

    public var hasRestoredDraft: Bool {
        !restoredMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !restoredEmail.isEmpty
            || !restoredFiles.isEmpty || droppedFileCount > 0 || restoredIncludeWindow
    }

    public init(store: UserDefaults = PacerPreferences.privateStore,
                debounce: Duration = .milliseconds(500)) {
        self.store = store
        self.debounce = debounce
        restoredMessage = store.string(forKey: Self.messageKey) ?? ""
        restoredEmail = store.string(forKey: Self.emailKey) ?? ""
        restoredKind = store.string(forKey: Self.kindKey).flatMap(FeedbackKind.init(rawValue:)) ?? .idea
        let saved = store.stringArray(forKey: Self.filesKey) ?? []
        var found: [URL] = []
        for path in saved {
            var isDirectory: ObjCBool = false
            if FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory), !isDirectory.boolValue {
                found.append(URL(fileURLWithPath: path))
            }
        }
        restoredFiles = found
        droppedFileCount = saved.count - found.count
        restoredIncludeWindow = store.bool(forKey: Self.includeWindowKey)
    }

    /// Starts the next report in the same window with `form`
    /// (`Snapshot.forAnother`): forgets the draft, and from here a form that
    /// holds nothing but the email carried over is no draft either. A clear
    /// alone would not do: the window's own edits reach `update` after the
    /// click, in an order nothing promises, and one of them carries that email.
    public func startAnother(_ form: Snapshot) {
        clear()
        carriedEmail = form.email
    }

    /// Nothing but what Send Another carried over.
    private func isCarriedOnly(_ snapshot: Snapshot) -> Bool {
        guard let carriedEmail else { return false }
        return snapshot.email == carriedEmail && snapshot.message.isEmpty && snapshot.files.isEmpty
            && !snapshot.includeWindow
    }

    /// Records the current form; written after `debounce` of quiet.
    public func update(_ snapshot: Snapshot) {
        // Like an emptied form: nothing to restore, and nothing left stored.
        pending = isCarriedOnly(snapshot) ? Snapshot(kind: snapshot.kind) : snapshot
        timer?.cancel()
        let wait = debounce
        timer = Task { [weak self] in
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled else { return }
            self?.flush()
        }
    }

    /// Writes any pending text now. No-op when nothing changed since the last
    /// write, so a flush after `clear()` (the window closing after a send)
    /// cannot bring a sent message back.
    public func flush() {
        timer?.cancel()
        timer = nil
        guard let pending else { return }
        self.pending = nil
        write(pending)
    }

    /// Forgets the draft: after a successful send, or when it is discarded.
    public func clear() {
        timer?.cancel()
        timer = nil
        pending = nil
        removeAll()
    }

    private func removeAll() {
        for key in [Self.messageKey, Self.emailKey, Self.kindKey, Self.filesKey, Self.includeWindowKey] {
            store.removeObject(forKey: key)
        }
    }

    private func write(_ draft: Snapshot) {
        writeCount += 1
        // An emptied form is no draft, not an empty one to restore.
        if draft.isEmpty {
            removeAll()
        } else {
            store.set(draft.message, forKey: Self.messageKey)
            store.set(draft.email, forKey: Self.emailKey)
            store.set(draft.kind.rawValue, forKey: Self.kindKey)
            store.set(draft.files.map(\.path), forKey: Self.filesKey)
            store.set(draft.includeWindow, forKey: Self.includeWindowKey)
        }
    }
}
