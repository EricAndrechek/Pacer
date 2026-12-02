import Foundation
import Testing
@testable import PacerCore

/// The poller posts `PacerAccountChange.didActivate` on its own queue the
/// moment it makes another account active (#254). `post` waits for any
/// observer queued on `.main`, so `EngineHost`'s used to hold the poller, and
/// every lane behind the switch, for as long as main was busy, which during a
/// switch is the longest it ever is (#456).
@Suite("An account switch's post never waits for the main thread (#456)")
struct AccountSwitchPostTests {

    @Test func aBusyMainDoesNotHoldThePost() async throws {
        let container = try PacerStore.makeInMemoryContainer()
        let host = await MainActor.run { EngineHost(container: container) }
        await host.activeSeed?.value
        let id = "org-456-\(UUID().uuidString.prefix(8))"

        // Main is held busy until the post has returned, or for 10 s: a
        // stand-in for the redraws and recomputes a switch fans out to.
        // `freed` is set as it lets go. Judged by order, not a time, so a
        // loaded machine cannot fail it: a post that waits for main returns
        // only after main lets go, which it does only at the 10 s cap.
        let mainBusy = DispatchSemaphore(value: 0)
        let postReturned = DispatchSemaphore(value: 0)
        let freed = Flag()
        DispatchQueue.main.async {
            mainBusy.signal()
            _ = postReturned.wait(timeout: .now() + 10)
            freed.set()
        }
        // The post as the poller makes it: off main. On a thread of its own,
        // not GCD's global pool, which the full parallel suite can saturate.
        let (elapsed, mainWasStillBusy): (TimeInterval, Bool) = await withCheckedContinuation { c in
            Thread {
                mainBusy.wait()
                let start = Date()
                PacerAccountChange(activeAccountId: id, since: start).post(from: nil)
                let stillBusy = !freed.isSet
                postReturned.signal()
                c.resume(returning: (Date().timeIntervalSince(start), stillBusy))
            }.start()
        }
        #expect(mainWasStillBusy, "the post waited \(elapsed) s, until main was free")

        // The host still follows the switch, once main is free: it builds
        // the new account's engine. Not judged by `activeAccountId`, which a
        // parallel suite's activation can move on again before this looks
        // (every host hears every post).
        var followed = false
        for _ in 0..<500 where !followed {
            try await Task.sleep(for: .milliseconds(20))
            followed = await MainActor.run { host.scopes.contains(.account(id)) }
        }
        #expect(followed, "the engine host never moved to the new account")
    }
}

private final class Flag: @unchecked Sendable {
    private let lock = NSLock()
    private var value = false
    func set() { lock.withLock { value = true } }
    var isSet: Bool { lock.withLock { value } }
}
