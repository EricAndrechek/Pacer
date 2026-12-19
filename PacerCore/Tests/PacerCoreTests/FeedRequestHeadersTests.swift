import Foundation
import Testing
@testable import PacerCore

@Suite("Feed request headers")
struct FeedRequestHeadersTests {
    static let now = Date(timeIntervalSince1970: 1_800_000_000)
    static func ago(_ hours: Double) -> Date { now.addingTimeInterval(-hours * 3600) }

    @Test("bucket boundaries")
    func buckets() {
        func b(_ h: Double?) -> String { FeedRequestHeaders.sinceBucket(since: h.map(Self.ago), now: Self.now) }
        #expect(b(nil) == "never")
        #expect(b(0) == "lt1h")
        #expect(b(0.99) == "lt1h")
        #expect(b(1) == "1-6h")
        #expect(b(5.99) == "1-6h")
        #expect(b(6) == "6-12h")
        #expect(b(11.99) == "6-12h")
        #expect(b(12) == "12-24h")
        #expect(b(23.99) == "12-24h")
        #expect(b(24) == "1-7d")
        #expect(b(167.99) == "1-7d")
        #expect(b(168) == "gt7d")
        #expect(b(-5) == "lt1h")
    }

    @Test("manual vs scheduled")
    func kinds() {
        let m = FeedRequestHeaders.headers(check: .manual, since: nil, now: Self.now)
        #expect(m["X-Pacer-Check"] == "manual")
        #expect(m["X-Pacer-Since-Last-Check"] == "never")
        #expect(m["X-Pacer-Id"] == nil)
        let s = FeedRequestHeaders.headers(check: .scheduled, since: Self.ago(2), now: Self.now)
        #expect(s["X-Pacer-Check"] == "scheduled")
        #expect(s["X-Pacer-Since-Last-Check"] == "1-6h")
    }

    final class Flag: @unchecked Sendable { var on = true }

    @Test("id present iff usage is on, decided on every call")
    func idPerCall() {
        let usage = Flag()
        func h() -> [String: String] {
            FeedRequestHeaders.idHeader(usageAllowed: { usage.on }, isNormalLaunch: { true }, installId: { "abc" })
        }
        #expect(h() == ["X-Pacer-Id": "abc"])
        usage.on = false
        #expect(h().isEmpty)
        usage.on = true
        #expect(h()["X-Pacer-Id"] == "abc")
    }

    @Test("no id outside a normal launch or before one exists")
    func idGuards() {
        #expect(FeedRequestHeaders.idHeader(usageAllowed: { true }, isNormalLaunch: { false }, installId: { "abc" }).isEmpty)
        #expect(FeedRequestHeaders.idHeader(usageAllowed: { true }, isNormalLaunch: { true }, installId: { nil }).isEmpty)
        #expect(FeedRequestHeaders.idHeader(usageAllowed: { true }, isNormalLaunch: { true }, installId: { "" }).isEmpty)
    }

    static var utc: Calendar { var c = Calendar(identifier: .gregorian); c.timeZone = TimeZone(identifier: "UTC")!; return c }

    @Test("first request of the local day carries X-Pacer-First-Today, later ones do not, a new day does again")
    func firstToday() throws {
        let holder = TestDefaults(prefix: "feedfirst")
        let store = holder.defaults
        defer { holder.cleanup() }
        func h(_ t: Date) -> [String: String] {
            FeedRequestHeaders.firstTodayHeader(store: store, now: t, record: true, calendar: Self.utc)
        }
        let morning = Date(timeIntervalSince1970: 1_800_000_000)  // 2027-01-15 08:00 UTC
        #expect(h(morning) == ["X-Pacer-First-Today": "1"])
        #expect(h(morning.addingTimeInterval(3600)).isEmpty)
        #expect(h(morning.addingTimeInterval(10 * 3600)).isEmpty)
        // Day rollover (local midnight, here UTC).
        #expect(h(morning.addingTimeInterval(17 * 3600)) == ["X-Pacer-First-Today": "1"])
        #expect(h(morning.addingTimeInterval(18 * 3600)).isEmpty)
    }

    @Test("outside the user's own app nothing is sent and the day is not used up")
    func firstTodayNotRecorded() throws {
        let holder = TestDefaults(prefix: "feedfirst")
        let store = holder.defaults
        defer { holder.cleanup() }
        let t = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(FeedRequestHeaders.firstTodayHeader(store: store, now: t, record: false, calendar: Self.utc).isEmpty)
        #expect(store.string(forKey: PacerPreferenceKeys.appcastLastFirstToday) == nil)
        #expect(!FeedRequestHeaders.firstTodayHeader(store: store, now: t, record: true, calendar: Self.utc).isEmpty)
        #expect(store.string(forKey: PacerPreferenceKeys.appcastLastFirstToday) == "2027-01-15")
    }

    @Test("build header: release or debug, nothing else")
    func buildValue() {
        #expect(FeedRequestHeaders.buildHeader("release") == ["X-Pacer-Build": "release"])
        #expect(FeedRequestHeaders.buildHeader("debug") == ["X-Pacer-Build": "debug"])
        #expect(FeedRequestHeaders.buildHeader("beta").isEmpty)
    }

    @Test("X-Pacer-* is stripped from download requests, other headers stay")
    func strip() {
        let r = NSMutableURLRequest(url: URL(string: "https://github.com/x.dmg")!)
        r.setValue("abc", forHTTPHeaderField: "X-Pacer-Id")
        r.setValue("manual", forHTTPHeaderField: "x-pacer-check")
        r.setValue("Sparkle", forHTTPHeaderField: "User-Agent")
        FeedRequestHeaders.strip(r)
        #expect(r.allHTTPHeaderFields == ["User-Agent": "Sparkle"])
        #expect(FeedRequestHeaders.strippingPacerHeaders(["X-Pacer-Id": "a", "Accept": "*/*"]) == ["Accept": "*/*"])
    }

    @Test("only our own site counts for release notes")
    func site() {
        #expect(FeedRequestHeaders.isPacerSite(URL(string: "https://pacer.andrechek.com/n.html")))
        #expect(!FeedRequestHeaders.isPacerSite(URL(string: "https://github.com/n.html")))
        #expect(!FeedRequestHeaders.isPacerSite(nil))
    }

    @Test("PACER_TELEMETRY=off removes the id")
    func envOff() {
        #expect(FeedRequestHeaders.mayCarryId(isNormalLaunch: true, environment: [:]))
        #expect(!FeedRequestHeaders.mayCarryId(isNormalLaunch: true, environment: ["PACER_TELEMETRY": "off"]))
        #expect(!FeedRequestHeaders.mayCarryId(isNormalLaunch: false, environment: [:]))
    }

    @Test("previous check is read before it is overwritten")
    func previous() throws {
        let holder = TestDefaults(prefix: "feedheaders")
        let store = holder.defaults
        defer { holder.cleanup() }
        let k = "k"
        #expect(FeedRequestHeaders.previousCheck(key: k, store: store, now: Self.now, record: true) == nil)
        let later = Self.now.addingTimeInterval(7 * 3600)
        let seen = FeedRequestHeaders.previousCheck(key: k, store: store, now: later, record: true)
        #expect(seen == Self.now)
        #expect(FeedRequestHeaders.sinceBucket(since: seen, now: later) == "6-12h")
        // Not recorded outside a normal launch.
        _ = FeedRequestHeaders.previousCheck(key: k, store: store, now: later.addingTimeInterval(99), record: false)
        #expect(store.object(forKey: k) as? Date == later)
    }
}
