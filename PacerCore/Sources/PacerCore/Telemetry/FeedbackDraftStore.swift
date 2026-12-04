import Foundation

/// The Send Feedback window's unsent message and email, kept so a restart, a
/// crash or a stray close never costs someone what they typed.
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

    private let store: UserDefaults
    private let debounce: Duration
    private var pending: (message: String, email: String)?
    private var timer: Task<Void, Never>?

    /// What was saved before this instance, for the window to prefill.
    public let restoredMessage: String
    public let restoredEmail: String
    /// How many times the store was written; the debounce's test hook.
    public private(set) var writeCount = 0

    public var hasRestoredDraft: Bool {
        !restoredMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !restoredEmail.isEmpty
    }

    public init(store: UserDefaults = PacerPreferences.privateStore,
                debounce: Duration = .milliseconds(500)) {
        self.store = store
        self.debounce = debounce
        restoredMessage = store.string(forKey: Self.messageKey) ?? ""
        restoredEmail = store.string(forKey: Self.emailKey) ?? ""
    }

    /// Records the current text; written after `debounce` of quiet.
    public func update(message: String, email: String) {
        pending = (message, email)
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
        write(message: pending.message, email: pending.email)
    }

    /// Forgets the draft: after a successful send, or when it is discarded.
    public func clear() {
        timer?.cancel()
        timer = nil
        pending = nil
        store.removeObject(forKey: Self.messageKey)
        store.removeObject(forKey: Self.emailKey)
    }

    private func write(message: String, email: String) {
        writeCount += 1
        // An emptied box is no draft, not an empty one to restore.
        if message.isEmpty && email.isEmpty {
            store.removeObject(forKey: Self.messageKey)
            store.removeObject(forKey: Self.emailKey)
        } else {
            store.set(message, forKey: Self.messageKey)
            store.set(email, forKey: Self.emailKey)
        }
    }
}
