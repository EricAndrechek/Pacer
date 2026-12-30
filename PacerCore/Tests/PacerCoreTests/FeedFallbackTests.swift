import Foundation
import Testing
@testable import PacerCore

@Suite("Feed fallbacks")
struct FeedFallbackTests {
    // MARK: appcast URL choice

    @Test func appcastChooserWalksPrimaryFallbackPrimary() {
        var c = FeedFallback.AppcastChooser()
        #expect(c.feedURLString == nil && !c.usesFallback)
        #expect(c.finished(failure: nil) == .none)
        #expect(c.feedURLString == nil)

        let f = FeedFallback.Failure(domain: NSURLErrorDomain, code: NSURLErrorTimedOut)
        #expect(c.finished(failure: f) == .none)
        #expect(c.feedURLString == FeedFallback.appcastURL.absoluteString)
        #expect(c.feedURLString == FeedFallback.appcastURL.absoluteString)   // asking twice changes nothing
        #expect(c.usesFallback)

        // The fallback check fails too: reported as failed, and the primary is next anyway.
        #expect(c.finished(failure: f) == .report(primary: f, fallbackOK: false))
        #expect(c.feedURLString == nil)

        #expect(c.finished(failure: f) == .none)
        #expect(c.finished(failure: nil) == .report(primary: f, fallbackOK: true))
        #expect(c.feedURLString == nil)
    }

    /// The shape Sparkle 2.10.1 really raises: 2001 wrapped three times around the NSURLError.
    static func nested2001(_ inner: NSError) -> NSError {
        var e = inner
        for _ in 0..<3 { e = NSError(domain: "SUSparkleErrorDomain", code: 2001, userInfo: [NSUnderlyingErrorKey: e]) }
        return e
    }

    @Test(arguments: [NSURLErrorTimedOut, NSURLErrorCannotFindHost, NSURLErrorSecureConnectionFailed,
                      NSURLErrorServerCertificateUntrusted, NSURLErrorBadServerResponse])
    func aFailedFeedFetchIsTheInnermostNetworkError(code: Int) {
        let e = Self.nested2001(NSError(domain: NSURLErrorDomain, code: code))
        #expect(FeedFallback.appcastFailure(e, feedLoaded: false) == .init(domain: NSURLErrorDomain, code: code))
    }

    /// #905: the check-in said `2001:2001`, the second one being Sparkle's own again.
    @Test func theCauseOfAFailedCheckIsTheNetworkErrorAtTheBottom() throws {
        let error = Self.nested2001(NSError(domain: NSURLErrorDomain, code: NSURLErrorTimedOut))
        let cause = try #require(FeedFallback.cause(of: error))
        let detail = UpdateOutcomeLog.errorDetail(domain: error.domain, code: error.code,
                                                  underlyingDomain: cause.domain, underlyingCode: cause.code)
        #expect(detail == "error_sparkle_2001:error_nsurlerrordomain_-1001")
        #expect(FeedFallback.cause(of: NSError(domain: "SUSparkleErrorDomain", code: 1000)) == nil)
    }

    /// Sentry PACER-2S: a Mac waking offline reported -1009 whose innermost
    /// error was CFNetwork's domain, not Foundation's. Offline in either domain
    /// is the Mac's state: counted, never a problem; the domain is allow-listed.
    @Test(arguments: [NSURLErrorDomain, kCFErrorDomainCFNetwork as String])
    func offlineInEitherLoadingDomainIsOffline(domain: String) {
        for code in [NSURLErrorNotConnectedToInternet, NSURLErrorDataNotAllowed] {
            let failure = FeedFallback.appcastFailure(Self.nested2001(NSError(domain: domain, code: code)), feedLoaded: false)
            #expect(failure == .init(domain: domain, code: code))
            #expect(failure.map(FeedFallback.isOffline) == true)
        }
        #expect(FeedFallback.isOffline(.init(domain: domain, code: NSURLErrorTimedOut)) == false)
        #expect(FeedFallback.appcastFailure(Self.nested2001(NSError(domain: domain, code: NSURLErrorCancelled)),
                                            feedLoaded: false) == nil)
        #expect(FeedFallback.Failure.allowedDomain(domain) == domain)
    }

    @Test func anHttp503ComesThroughWithItsStatus() {
        let inner = NSError(domain: NSURLErrorDomain, code: NSURLErrorBadServerResponse, userInfo: ["statusCode": 503])
        #expect(FeedFallback.appcastFailure(Self.nested2001(inner), feedLoaded: false)?.httpStatus == 503)
    }

    @Test func anArchiveFailureAfterTheFeedLoadedIsNotTheFeed() {
        let e = Self.nested2001(NSError(domain: NSURLErrorDomain, code: NSURLErrorTimedOut))
        #expect(FeedFallback.appcastFailure(e, feedLoaded: true) == nil)
    }

    @Test func otherCyclesEndingsAreNotFeedFailures() {
        let none = NSError(domain: "SUSparkleErrorDomain", code: 1001)
        #expect(FeedFallback.appcastFailure(none, feedLoaded: false) == nil)           // up to date
        #expect(FeedFallback.appcastFailure(NSError(domain: "SUSparkleErrorDomain", code: 4005), feedLoaded: false) == nil)  // install
        #expect(FeedFallback.appcastFailure(Self.nested2001(NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled)),
                                            feedLoaded: false) == nil)
        #expect(FeedFallback.appcastFailure(NSError(domain: "SUSparkleErrorDomain", code: 1000), feedLoaded: false)?.code == 1000)
        #expect(FeedFallback.appcastFailure(NSError(domain: NSURLErrorDomain, code: -1001), feedLoaded: false)?.code == -1001)
    }

    // MARK: reporting

    @Test func problemIsRateLimitedPerFeedPerDay() {
        let holder = TestDefaults(prefix: "feedfallback")
        let store = holder.defaults
        defer { holder.cleanup() }
        let f = FeedFallback.Failure(domain: NSURLErrorDomain, code: -1001)
        let t0 = Date(timeIntervalSince1970: 1_800_000_000)
        var counts: [String: Int] = [:]
        let count: (String) -> Void = { counts[$0, default: 0] += 1 }
        #expect(FeedFallback.report(feed: .appcast, failure: f, fallbackOK: true, now: t0, store: store, counter: count))
        #expect(!FeedFallback.report(feed: .appcast, failure: f, fallbackOK: true, now: t0 + 23 * 3600, store: store, counter: count))
        #expect(FeedFallback.report(feed: .appcast, failure: f, fallbackOK: false, now: t0 + 24 * 3600, store: store, counter: count))
        #expect(counts["feed.fallback_used.appcast"] == 3)
    }

    @Test func offlineIsCountedNeverAProblem() {
        let holder = TestDefaults(prefix: "feedfallback")
        let store = holder.defaults
        defer { holder.cleanup() }
        var counts: [String: Int] = [:]
        for code in [NSURLErrorNotConnectedToInternet, NSURLErrorDataNotAllowed] {
            let f = FeedFallback.Failure(domain: NSURLErrorDomain, code: code)
            #expect(!FeedFallback.report(feed: .appcast, failure: f, fallbackOK: false, store: store,
                                         counter: { counts[$0, default: 0] += 1 }))
        }
        #expect(counts == ["feed.offline.appcast": 2])
        #expect(store.object(forKey: FeedFallback.problemKey(.appcast)) == nil)
    }

    @Test func attributesAreAllowListed() {
        let a = FeedFallback.problemAttributes(
            feed: .appcast, failure: .init(domain: NSURLErrorDomain, code: NSURLErrorBadServerResponse, httpStatus: 503), fallbackOK: false)
        #expect(a == [
            "feed": .string("appcast"), "error.domain": .string(NSURLErrorDomain),
            "error.code": .int(NSURLErrorBadServerResponse),
            "http.status": .int(503), "fallback": .string("failed"),
        ])
        let odd = FeedFallback.Failure(domain: "/Users/someone/secret", code: 1)
        #expect(odd.domain == "other")
        #expect(FeedFallback.problemAttributes(feed: .appcast, failure: odd, fallbackOK: true)["http.status"] == nil)
    }
}

@Suite("Update retry policy")
struct UpdateRetryPolicyTests {
    @Test func downloadBackoffIsThirtyMinutesThenTwoHoursThenNormal() {
        #expect(UpdateRetryPolicy.downloadRetryDelay(afterFailures: 1) == 1800)
        #expect(UpdateRetryPolicy.downloadRetryDelay(afterFailures: 2) == 7200)
        #expect(UpdateRetryPolicy.downloadRetryDelay(afterFailures: 3) == nil)
        #expect(UpdateRetryPolicy.downloadRetryDelay(afterFailures: 0) == nil)
    }

    @Test func catchUpOnlyWhenTheBuildChanged() {
        #expect(!UpdateRetryPolicy.needsCatchUpCheck(previousBuild: nil, currentBuild: "5"))
        #expect(!UpdateRetryPolicy.needsCatchUpCheck(previousBuild: "5", currentBuild: "5"))
        #expect(UpdateRetryPolicy.needsCatchUpCheck(previousBuild: "4", currentBuild: "5"))
        #expect(UpdateRetryPolicy.catchUpDelay == 120)
    }

    @Test func downloadProblemIsAllowListedAndRateLimitedWithTheFeeds() {
        let a = FeedFallback.downloadProblemAttributes(domain: "SUSparkleErrorDomain", code: 2001,
                                                       underlyingDomain: NSURLErrorDomain, underlyingCode: -1001)
        #expect(a == ["feed": .string("update_archive"), "error.domain": .string("SUSparkleErrorDomain"),
                      "error.code": .int(2001), "error.underlying_domain": .string(NSURLErrorDomain),
                      "error.underlying_code": .int(-1001)])
        #expect(FeedFallback.downloadProblemAttributes(domain: "weird/path", code: 1, underlyingDomain: nil, underlyingCode: nil)
            == ["feed": .string("update_archive"), "error.domain": .string("other"), "error.code": .int(1)])
        let holder = TestDefaults(prefix: "feedfallback")
        let store = holder.defaults
        defer { holder.cleanup() }
        let t = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(FeedFallback.reportDownloadFailure(domain: "x", code: 1, underlyingDomain: nil, underlyingCode: nil, now: t, store: store))
        #expect(!FeedFallback.reportDownloadFailure(domain: "x", code: 1, underlyingDomain: nil, underlyingCode: nil, now: t + 3600, store: store))
    }
}
