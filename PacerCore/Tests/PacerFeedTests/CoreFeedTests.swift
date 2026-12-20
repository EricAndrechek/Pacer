import Foundation
import PacerClient
import PacerTestSandbox
import Testing
@testable import PacerFeed

@Suite("What the app hears from the daemon")
@MainActor
struct CoreFeedTests {

    /// Counts how often `feed` says that answers about `topics` can be others.
    @MainActor
    private final class Ear {
        private(set) var heard = 0
        private var listening: Task<Void, Never>?

        init(_ feed: CoreFeed, _ topics: Set<Topic>) {
            let (wakes, wake) = AsyncStream.makeStream(of: Void.self)
            feed.tell(wake, of: topics)
            listening = Task { [weak self] in
                for await _ in wakes { self?.heard += 1 }
            }
        }

        func stop() { listening?.cancel() }
    }

    @Test func eachHearsOnceAtFirstAndThenOnlyOfItsTopics() async {
        let rig = Rig()
        await rig.start()
        let limits = Ear(rig.feed, [.limits])
        let usage = Ear(rig.feed, [.usage, .sessions])
        #expect(await until { limits.heard == 1 && usage.heard == 1 })
        rig.changes.say("usage")
        #expect(await until { usage.heard == 2 })
        rig.changes.say("limits", "sessions")
        #expect(await until { usage.heard == 3 && limits.heard == 2 })
        // A topic that only a newer app knows.
        rig.changes.say("weather")
        rig.changes.say("limits")
        #expect(await until { limits.heard == 3 })
        #expect(usage.heard == 3)
        rig.feed.stop()
    }

    @Test func nobodyHearsAnythingWhileAsleepAndEachOnceOnWaking() async {
        let rig = Rig()
        await rig.start()
        let limits = Ear(rig.feed, [.limits])
        let usage = Ear(rig.feed, [.usage])
        #expect(await until { limits.heard == 1 && usage.heard == 1 })
        rig.sleep()
        for _ in 0..<3 { rig.changes.say("usage") }
        // The last one, so the others came before it.
        rig.changes.say("gaps")
        #expect(await until { rig.feed.pending == [.usage, .gaps] })
        #expect(usage.heard == 1)
        rig.wake()
        #expect(await until { usage.heard == 2 })
        await aMoment()
        #expect(usage.heard == 2)
        // Nothing of its own changed.
        #expect(limits.heard == 1)
        rig.feed.stop()
    }

    @Test func aDaemonThatStaysAwayIsSilentSinceItWent() async {
        let rig = Rig(patience: .milliseconds(200))
        #expect(rig.feed.engine == .unknown)
        await rig.start()
        #expect(rig.feed.engine == Rig.engine)
        let before = Date()
        rig.daemon.stop()
        rig.changes.hangUp()
        #expect(await until { if case .silent = rig.feed.engine { true } else { false } })
        guard case .silent(let since) = rig.feed.engine else { return }
        #expect(since.timeIntervalSince(before) >= 0)
        rig.feed.stop()
    }

    @Test func aDaemonThatIsReplacedWasNeverSilent() async {
        let rig = Rig(patience: .seconds(60))
        await rig.start()
        rig.changes.hangUp()
        #expect(await until { rig.changes.listeners == 2 })
        #expect(rig.feed.engine == Rig.engine)
        rig.feed.stop()
    }

    @Test func noDaemonAtAllIsSilentToo() async {
        let feed = CoreFeed(client: PacerClient(socket: FakeDaemon.place()), patience: .milliseconds(50))
        var told = 0
        feed.whenSilent = { told += 1 }
        feed.start()
        #expect(await until { if case .silent = feed.engine { true } else { false } })
        // Whoever runs the daemon is told once, and not each time that it was tried again.
        feed.start()
        try? await Task.sleep(for: .milliseconds(300))
        #expect(told == 1)
        feed.stop()
    }

    /// The button on the line that says the engine does not answer.
    @Test func startingAgainFindsADaemonThatCame() async {
        let place = FakeDaemon.place()
        let feed = CoreFeed(client: PacerClient(socket: place), patience: .milliseconds(50))
        feed.start()
        #expect(await until { if case .silent = feed.engine { true } else { false } })
        let changes = Rig.Changes()
        let daemon = FakeDaemon(at: place) { request in
            if request.path == "/" { request.answer(body: #"{"name":"pacer","version":"2.0","schemaVersion":1}"#) } else { changes.listen(request) }
        }
        feed.start()
        #expect(await until { feed.engine == .answering(EngineBuild(version: "2.0", build: nil)) })
        feed.stop()
        daemon.stop()
    }
}
