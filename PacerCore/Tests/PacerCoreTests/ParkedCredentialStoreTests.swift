import Foundation
import Testing
@testable import PacerCore

// The store is what lets Pacer keep a live Claude Code token for an account it
// is not signed into, and it reads other tools' keychain items to do it. So the
// properties that matter are about restraint: it reads only what changed, it
// never retries a read that failed, and it reads nothing of the switcher's
// when the user has turned that off (#170).

@Suite("Parked credential store")
struct ParkedCredentialStoreTests {

    private final class Reads: @unchecked Sendable {
        private let lock = NSLock()
        private var log: [String] = []
        func note(_ item: ParkedCredentialStore.Item) {
            lock.lock(); log.append("\(item.service)|\(item.account ?? "")"); lock.unlock()
        }
        var count: Int { lock.lock(); defer { lock.unlock() }; return log.count }
        var all: [String] { lock.lock(); defer { lock.unlock() }; return log }
    }

    private final class Box<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var _value: T
        init(_ v: T) { _value = v }
        var value: T {
            get { lock.lock(); defer { lock.unlock() }; return _value }
            set { lock.lock(); _value = newValue; lock.unlock() }
        }
        func mutate(_ change: (inout T) -> Void) {
            lock.lock(); change(&_value); lock.unlock()
        }
    }

    private static func blob(_ token: String, expires: Date = Date().addingTimeInterval(3600)) -> Data {
        let body: [String: Any] = ["claudeAiOauth": [
            "accessToken": token,
            "expiresAt": Int64(expires.timeIntervalSince1970) * 1000,
        ]]
        return try! JSONSerialization.data(withJSONObject: body)
    }

    private static func item(_ service: String, _ account: String?, _ modified: TimeInterval?) -> ParkedCredentialStore.Item {
        .init(service: service, account: account,
              modified: modified.map { Date(timeIntervalSince1970: $0) })
    }

    @Test("switcher items, profile items, and nothing else")
    func classification() {
        typealias S = ParkedCredentialStore
        #expect(S.kind(service: "claude-swap", account: "account-1-someone@example.com") == .switcher)
        #expect(S.kind(service: "claude-swap", account: "account-1-someone@example.com.prev") == nil)
        #expect(S.kind(service: "claude-swap", account: "settings") == nil)
        #expect(S.kind(service: "Claude Code-credentials-1a2b3c4d", account: "me") == .profile)
        #expect(S.kind(service: "Claude Code-credentials", account: "me") == nil)
        #expect(S.kind(service: "Claude Safe Storage", account: "Claude") == nil)
    }

    @Test("an item is read once, and again only when its modification date moves")
    func readsOnlyChangedItems() {
        let reads = Reads()
        let items = Box([Self.item("claude-swap", "account-1-a@example.com", 100),
                         Self.item("claude-swap", "account-2-b@example.com", 100)])
        let store = ParkedCredentialStore(
            listItems: { items.value },
            read: { item in reads.note(item); return .data(Self.blob("tok-\(item.account!)")) },
            switcherEnabled: { true })

        #expect(store.credentials().count == 2)
        #expect(store.credentials().count == 2)
        #expect(reads.count == 2)

        // cswap refreshed account 2's copy.
        items.value = [Self.item("claude-swap", "account-1-a@example.com", 100),
                       Self.item("claude-swap", "account-2-b@example.com", 200)]
        #expect(store.credentials().count == 2)
        #expect(reads.count == 3)
        #expect(reads.all.last == "claude-swap|account-2-b@example.com")
    }

    /// A profile item holding a token that expired months ago used to cost a
    /// `security` subprocess on every discovery.
    @Test("a dead profile item is read once, not on every discovery")
    func deadProfileItemIsReadOnce() {
        let reads = Reads()
        let store = ParkedCredentialStore(
            listItems: { [Self.item("Claude Code-credentials-1a2b3c4d", "me", 100)] },
            read: { item in
                reads.note(item)
                return .data(Self.blob("old", expires: Date(timeIntervalSince1970: 1_000)))
            },
            switcherEnabled: { true })
        for _ in 0..<5 { _ = store.credentials() }
        #expect(reads.count == 1)
    }

    /// The Claude Desktop lesson: a read that makes macOS ask for a password
    /// must not ask again every few minutes.
    @Test("a failed read stops that kind for the session, and keeps what it had")
    func failureLatches() {
        let reads = Reads()
        let items = Box([Self.item("claude-swap", "account-1-a@example.com", 100)])
        let fail = Box(false)
        let store = ParkedCredentialStore(
            listItems: { items.value },
            read: { item in
                reads.note(item)
                return fail.value ? .failed("access denied") : .data(Self.blob("tok"))
            },
            switcherEnabled: { true })
        #expect(store.credentials().map(\.accessToken) == ["tok"])

        fail.value = true
        items.value = [Self.item("claude-swap", "account-1-a@example.com", 200),
                       Self.item("claude-swap", "account-2-b@example.com", 200)]
        _ = store.credentials()
        let afterFailure = reads.count
        #expect(store.switcherStatus().failure == "access denied")

        // More changes: nothing is read, and the token already held stays.
        items.value = [Self.item("claude-swap", "account-1-a@example.com", 300),
                       Self.item("claude-swap", "account-2-b@example.com", 300)]
        #expect(store.credentials().map(\.accessToken) == ["tok"])
        #expect(reads.count == afterFailure)

        // Turning the setting off and on again is the user asking to retry.
        store.resetFailures()
        fail.value = false
        #expect(store.credentials().count == 2)
    }

    @Test("with the setting off, no switcher item is read; profile items still are")
    func optOut() {
        let reads = Reads()
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100),
                          Self.item("Claude Code-credentials-1a2b3c4d", "me", 100)] },
            read: { item in reads.note(item); return .data(Self.blob("tok-\(item.service)")) },
            switcherEnabled: { false })
        #expect(store.credentials().map(\.accessToken) == ["tok-Claude Code-credentials-1a2b3c4d"])
        #expect(reads.all == ["Claude Code-credentials-1a2b3c4d|me"])
    }

    @Test("status counts saved logins and the ones that gave a live token")
    func status() {
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100),
                          Self.item("claude-swap", "account-2-b@example.com", 100),
                          Self.item("claude-swap", "account-2-b@example.com.prev", 100)] },
            read: { item in
                item.account == "account-1-a@example.com"
                    ? .data(Self.blob("live"))
                    : .data(Self.blob("expired", expires: Date(timeIntervalSince1970: 1_000)))
            },
            switcherEnabled: { true })
        #expect(store.switcherStatus() == .init(saved: 2, usable: 0, failure: nil))
        _ = store.credentials()
        #expect(store.switcherStatus() == .init(saved: 2, usable: 1, failure: nil))
    }

    @Test("whether the last read got a usable token from the switcher's logins (#494)")
    func switcherLoginsRead() {
        let switcher = Self.item("claude-swap", "account-1-a@example.com", 100)
        let profile = Self.item("Claude Code-credentials-1a2b3c4d", "me", 100)
        func store(_ items: [ParkedCredentialStore.Item], enabled: Bool = true,
                   read: @escaping @Sendable (ParkedCredentialStore.Item) -> ParkedCredentialStore.ReadOutcome)
            -> ParkedCredentialStore {
            ParkedCredentialStore(listItems: { items }, read: read, switcherEnabled: { enabled })
        }
        let live = store([switcher]) { _ in .data(Self.blob("live")) }
        #expect(!live.switcherLoginsRead, "nothing read yet")
        _ = live.credentials()
        #expect(live.switcherLoginsRead)
        // Only an expired token; the setting off; only a profile's token.
        let expired = store([switcher]) { _ in .data(Self.blob("old", expires: Date(timeIntervalSince1970: 1_000))) }
        _ = expired.credentials()
        #expect(!expired.switcherLoginsRead)
        let off = store([switcher, profile], enabled: false) { _ in .data(Self.blob("tok")) }
        #expect(off.credentials().count == 1)
        #expect(!off.switcherLoginsRead)
        let profileOnly = store([profile]) { _ in .data(Self.blob("tok")) }
        _ = profileOnly.credentials()
        #expect(!profileOnly.switcherLoginsRead)
        // A failed read, though the token it had is still offered.
        let fail = Box(false)
        let items = Box([switcher])
        let failing = ParkedCredentialStore(
            listItems: { items.value },
            read: { _ in fail.value ? .failed("access denied") : .data(Self.blob("tok")) },
            switcherEnabled: { true })
        _ = failing.credentials()
        #expect(failing.switcherLoginsRead)
        fail.value = true
        items.value = [Self.item("claude-swap", "account-1-a@example.com", 200)]
        #expect(failing.credentials().map(\.accessToken) == ["tok"])
        #expect(!failing.switcherLoginsRead)
    }

    // MARK: - Locking (#413)
    //
    // A discovery lists the keychain and runs `security` per changed item, up
    // to 5 s each. It used to hold the store's lock for all of that, so
    // Settings' status and its "try now" reset waited on it.

    /// A `read` that announces itself and then waits to be let go: a
    /// `security` run in flight, for as long as the test wants.
    private final class HeldRead: @unchecked Sendable {
        let entered = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)
        func hold() { entered.signal(); release.wait() }
    }

    /// Runs `body` on another thread and says whether it finished in time.
    /// The caller always lets any held read go afterwards, so a regression
    /// fails the test instead of hanging it.
    /// Each step on a thread of its own, not `DispatchQueue.global()`: these
    /// tests hold a thread on purpose, and in the full parallel suite GCD's
    /// global pool is often at its thread limit, so a queued block did not
    /// start for minutes and every wait timed out (r092). A `Thread` always
    /// starts.
    private static func onThread(_ body: @escaping @Sendable () -> Void) {
        let thread = Thread { body() }
        thread.start()
    }

    private static func finishes(within seconds: TimeInterval, _ body: @escaping @Sendable () -> Void) -> Bool {
        let done = DispatchSemaphore(value: 0)
        Self.onThread { body(); done.signal() }
        return done.wait(timeout: .now() + seconds) == .success
    }

    @Test("status and reset do not wait for a discovery's reads")
    func settingsDoesNotWaitForReads() {
        let held = HeldRead()
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100)] },
            read: { _ in held.hold(); return .data(Self.blob("tok")) },
            switcherEnabled: { true })
        let discovery = DispatchSemaphore(value: 0)
        Self.onThread { _ = store.credentials(); discovery.signal() }
        #expect(held.entered.wait(timeout: .now() + 5) == .success)

        let quick = Self.finishes(within: 5) {
            _ = store.switcherStatus()
            store.resetFailures()
        }
        held.release.signal()
        #expect(quick, "Settings waited for a security run in flight")
        #expect(discovery.wait(timeout: .now() + 5) == .success)
        #expect(store.switcherStatus().usable == 1)
    }

    /// The user turns the setting off and on (a reset, then a discovery)
    /// while a read that is about to fail is still out. That failure predates
    /// the request to retry, so it must not latch over it.
    @Test("a reset while a failing read is out is still a retry")
    func resetDuringAFailingRead() {
        let held = HeldRead()
        let reads = Reads()
        let fail = Box(true)
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100)] },
            read: { item in
                reads.note(item)
                guard fail.value else { return .data(Self.blob("tok")) }
                held.hold()
                return .failed("access denied")
            },
            switcherEnabled: { true })
        let discovery = DispatchSemaphore(value: 0)
        Self.onThread { _ = store.credentials(); discovery.signal() }
        #expect(held.entered.wait(timeout: .now() + 5) == .success)

        let reset = Self.finishes(within: 5) { store.resetFailures() }
        fail.value = false
        held.release.signal()
        #expect(reset)
        #expect(discovery.wait(timeout: .now() + 5) == .success)

        #expect(store.switcherStatus().failure == nil)
        #expect(store.credentials().map(\.accessToken) == ["tok"])
        #expect(reads.count == 2)
    }

    /// Without a reset in between, the same failure latches as before.
    @Test("a failure with no reset in between still latches")
    func failureLatchesAcrossTheMerge() {
        let reads = Reads()
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100)] },
            read: { item in reads.note(item); return .failed("access denied") },
            switcherEnabled: { true })
        _ = store.credentials()
        _ = store.credentials()
        #expect(reads.count == 1)
        #expect(store.switcherStatus().failure == "access denied")
    }

    /// Two discoveries at once must not both read a changed item: on a
    /// keychain that prompts, that is two prompts.
    @Test("discoveries at once read a changed item once")
    func concurrentDiscoveriesReadOnce() {
        let reads = Reads()
        let store = ParkedCredentialStore(
            listItems: { [Self.item("claude-swap", "account-1-a@example.com", 100),
                          Self.item("Claude Code-credentials-1a2b3c4d", "me", 100)] },
            read: { item in
                reads.note(item)
                Thread.sleep(forTimeInterval: 0.05)
                return .data(Self.blob("tok-\(item.service)"))
            },
            switcherEnabled: { true })
        let counts = Box<[Int]>([])
        DispatchQueue.concurrentPerform(iterations: 4) { _ in
            let n = store.credentials().count
            counts.mutate { $0.append(n) }
        }
        #expect(counts.value == [2, 2, 2, 2])
        #expect(reads.count == 2)
    }

    @Test("the setting is on unless it has been turned off")
    func defaultsOn() {
        let holder = TestDefaults(prefix: "parked")
        defer { holder.cleanup() }
        let defaults = holder.defaults
        #expect(PacerPreferences.switcherCredentialsEnabled(from: defaults))
        defaults.set(false, forKey: PacerPreferenceKeys.switcherCredentialsEnabled)
        #expect(!PacerPreferences.switcherCredentialsEnabled(from: defaults))
    }
}
