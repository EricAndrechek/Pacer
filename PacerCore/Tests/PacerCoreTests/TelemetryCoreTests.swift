import Foundation
import Testing
@testable import PacerCore

@Suite("Telemetry core")
struct TelemetryCoreTests {

    @Test("a DSN parses into the envelope URL and auth header")
    func dsn() throws {
        let dsn = try #require(SentryEnvelope.DSN("https://abc123@o1.ingest.us.sentry.io/42"))
        #expect(dsn.envelopeURL.absoluteString == "https://o1.ingest.us.sentry.io/api/42/envelope/")
        #expect(dsn.authHeader.contains("sentry_key=abc123"))
        #expect(SentryEnvelope.DSN("not a dsn") == nil)
    }
}
