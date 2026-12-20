import Foundation
import Testing
@testable import PacerCore

@Suite("Launch origin")
struct LaunchOriginTests {
    /// What macOS 15 and 27 say of each way to open Pacer.
    @Test("an app that a person opens others with is a person, and nothing else is", arguments: [
        ("com.apple.finder", .person),
        ("com.apple.dock", .person),  // Launchpad too
        ("com.apple.campo", .person),  // Spotlight on 27
        ("com.example.launcher", .person),
        ("com.apple.loginwindow", .login),
        ("org.sparkle-project.Sparkle.Updater", .other),
        (nil, .other),  // `open`, `open -g`, and an updater that has ended
    ] as [(String?, LaunchOrigin)])
    func opener(_ opener: String?, _ expected: LaunchOrigin) {
        #expect(LaunchOrigin.of(opener: opener, isForWindow: false) == expected)
    }

    @Test("a mark speaks for a person, but never at login")
    func forWindow() {
        #expect(LaunchOrigin.of(opener: nil, isForWindow: true) == .person)
        #expect(LaunchOrigin.of(opener: "org.sparkle-project.Sparkle.Updater", isForWindow: true) == .person)
        #expect(LaunchOrigin.of(opener: "com.apple.loginwindow", isForWindow: true) == .login)
    }

    @Test("an update's mark holds for the next launch alone, and for a minute")
    func mark() {
        let holder = TestDefaults(prefix: "launch")
        defer { holder.cleanup() }
        let store = holder.defaults
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(!LaunchOrigin.takeComesBackToFront(now: now, store: store))
        for (seconds, expected) in [(5.0, true), (59, true), (60, false), (86_400, false), (-5, false)] {
            LaunchOrigin.comesBackToFront(now: now, store: store)
            #expect(LaunchOrigin.takeComesBackToFront(now: now + seconds, store: store) == expected)
            #expect(!LaunchOrigin.takeComesBackToFront(now: now + seconds, store: store))
        }
    }

    @Test("tallies accumulate and clear on drain")
    func tally() {
        let holder = TestDefaults(prefix: "launch")
        defer { holder.cleanup() }
        let store = holder.defaults
        for origin in [LaunchOrigin.login, .person, .other] { origin.record(store: store) }
        let first = LaunchOrigin.drain(store: store)
        #expect(first.login == 1 && first.manual == 2)
        let second = LaunchOrigin.drain(store: store)
        #expect(second.login == 0 && second.manual == 0)
    }

    /// Sentry PACER-N: the status read blocked the main thread for 2+ s.
    @Test("the login-item status is read off the main thread, even from the main actor")
    @MainActor
    func statusReadOffMain() async {
        #expect(pthread_main_np() != 0)
        let status = await LoginItemController.statusOffMain {
            #expect(pthread_main_np() == 0)
            return .enabled
        }
        #expect(status == .enabled)
    }
}
