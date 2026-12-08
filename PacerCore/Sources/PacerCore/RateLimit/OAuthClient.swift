import Foundation

/// Errors from `OAuthClient.fetchUsage`. The poller switches on these
/// to decide whether to back off, log-and-continue, or surface "no
/// credentials" silently. Most cases are recoverable — only the
/// `keychainMalformed` and `responseSchemaMismatch` cases imply Pacer
/// needs a code change to keep working.
public enum OAuthClientError: Error, Sendable {
    /// No Claude Code login on this machine. Steady state for a fresh
    /// install before the user signs into Claude Code; not an error
    /// from the user's perspective.
    case credentialsNotFound
    /// User declined the macOS keychain access prompt, or the daemon
    /// has no UI to show it. Recoverable by foregrounding the app once.
    case keychainAccessDenied
    /// Claude Code's blob shape changed and our decoder doesn't know it.
    /// Investigate before suppressing.
    case keychainMalformed(String)
    /// Some other `SecItemCopyMatching` status. Carries the raw OSStatus.
    case keychainStatus(OSStatus)
    /// Token expired locally — `expiresAt` in the past. Skip the call
    /// (it would 401 anyway) and let Claude Code refresh on its own;
    /// our next read picks up the new token.
    case tokenExpired(at: Date)
    /// Server replied 401. Token may have rotated mid-flight; try again
    /// next poll. Distinct from `tokenExpired` because the server is
    /// authoritative — we may get 401 even when our local clock thinks
    /// the token is fine (clock skew, mid-rotation race).
    case unauthorized(body: String)
    /// Server replied 429. `retryAfter` is parsed from the
    /// `Retry-After` header (seconds-form OR HTTP-date form), or nil
    /// when absent. Poller picks the larger of this and its own backoff.
    case rateLimited(retryAfter: TimeInterval?)
    /// Any other non-2xx response. Status carried for log routing,
    /// body truncated for context.
    case http(status: Int, body: String)
    /// URLSession-level failure: DNS, connection refused, TLS, the
    /// request was cancelled (Task cancellation), etc.
    case transport(underlying: Error)
    /// Body was 2xx but didn't decode into the schema we expect.
    /// Likely an Anthropic-side change to the response shape.
    case responseSchemaMismatch(String)
}

/// Typed wrapper around `GET https://api.anthropic.com/api/oauth/usage`,
/// the undocumented endpoint Claude Code itself polls for the rate-limit
/// banner. Schema verified live against Claude Code 2.1.x and matches
/// what every community statusline tool consumes; if Anthropic moves
/// or removes it, the whole ecosystem breaks at once and we'll know.
///
/// Two injection points for tests:
///   - `keychain` — a `KeychainOAuth` whose `rawReader` returns canned data.
///   - `transport` — a closure that takes a `URLRequest` and returns
///     `(Data, HTTPURLResponse)`. Production uses `URLSession.shared`.
///
/// All work happens off the main actor — `URLSession.data(for:)` is
/// cooperative-task-cancellable, and `KeychainOAuth.read()` is a fast
/// synchronous SecItem call. The client is `Sendable` so the poller
/// actor can hold and call it without isolation hops.
/// One credential the poller could spend, tagged with where it came
/// from. `source` lets the poller prefer a primary-account token
/// (keychain / manual override) when deciding which lane establishes
/// the account the whole pool is guarded against.
public struct CredentialCandidate: Sendable, Equatable {
    public enum Source: String, Sendable, Equatable, Codable {
        case override, keychain, held, desktop
        /// A credential kept for a login that is not currently signed in: a
        /// session profile's item, or an account switcher's saved copy.
        /// Distinct from `.keychain` because it is the only source that can
        /// speak for an account you are *not* using — see
        /// `ParkedCredentialStore`.
        case parked
    }
    public let credential: OAuthCredential
    public let source: Source
    public init(credential: OAuthCredential, source: Source) {
        self.credential = credential
        self.source = source
    }
}

public struct OAuthClient: Sendable {

    /// Anthropic's undocumented usage endpoint. Stable for ~a year;
    /// every community tool (claude-hud, ccstatusline, etc.) uses this
    /// exact URL.
    public static let endpoint = URL(string: "https://api.anthropic.com/api/oauth/usage")!

    /// Beta-channel header Claude Code sends with its own requests.
    /// This version returns 200 against live accounts; older values may
    /// also work but we send what we know is current.
    public static let betaHeader = "oauth-2025-04-20"

    /// We identify polling traffic honestly so Anthropic's logs can
    /// distinguish Pacer from first-party Claude Code. NOT impersonating
    /// claude-code/2.x — being identifiable matters more than being
    /// invisible if Anthropic ever audits ecosystem usage.
    public static let userAgent = "pacer/1.0 (+https://github.com/ericandrechek/pacer)"

    public typealias Transport = @Sendable (URLRequest) async throws -> (Data, HTTPURLResponse)

    private let keychain: KeychainOAuth
    /// Credentials an account switcher has stashed for logins that are not
    /// currently signed in.
    ///
    /// Injected rather than called statically, and that is not ceremony: the
    /// first version reached straight for the keychain from inside
    /// `candidateCredentials`, which meant every test — with a
    /// fully mocked keychain — quietly scanned the developer's real one and
    /// shelled out to `security` for each hit. One of them went from passing to
    /// polling zero times. Anything that touches the machine belongs behind the
    /// same seam as everything else here.
    private let parkedCredentials: @Sendable () -> [OAuthCredential]
    private let transport: Transport
    private let now: @Sendable () -> Date
    /// Optional manual access-token source. Default reads from the
    /// App Group UserDefaults entry that the Settings UI writes; tests
    /// inject a fixed closure. When this returns a non-empty value, the
    /// poller skips the keychain read entirely and uses the override
    /// directly — workaround for Claude Code 2.x not persisting
    /// refreshed tokens to the keychain (#6).
    private let tokenOverride: @Sendable () -> String?
    /// Claude Desktop credential source, consulted only when
    /// `desktopEnabled()` is true (the user opted in). Read-only.
    private let desktop: DesktopOAuth
    private let desktopEnabled: @Sendable () -> Bool
    /// Pacer's own persisted copy of a working token. Defaults to an
    /// in-memory store so tests and Settings probes never touch the real
    /// keychain; production passes `KeychainCredentialStore()` to persist.
    private let heldStore: HeldCredentialStoring
    /// Tokens the server has 401'd this process, so resolution won't re-pick
    /// a revoked one and instead falls through to the next-freshest.
    private let rejected: RejectedTokens
    /// Tracks Claude Desktop's token-file fingerprint so we re-read its
    /// keychain item — which can pop a macOS prompt "Always Allow" won't
    /// reliably silence — only when its tokens actually changed. See
    /// `DesktopReadGate`.
    private let desktopGate: DesktopReadGate
    /// Pacer's cached copy of Claude Desktop's `Claude Safe Storage` AES
    /// key. Since that key is stable for the life of the Desktop install,
    /// caching it lets `candidateCredentials` decrypt every future
    /// `config.json` change without re-reading the (prompt-risking)
    /// keychain item. See `KeychainDesktopKeyStore`.
    private let desktopKeyStore: DesktopKeyStoring

    /// How long before a held token's expiry we go back to the sources for a
    /// fresher one. Until then we serve the held copy without touching
    /// Claude's keychain / Desktop store at all.
    private static let refreshLeadTime: TimeInterval = 10 * 60

    public init(
        keychain: KeychainOAuth = KeychainOAuth(),
        parkedCredentials: @escaping @Sendable () -> [OAuthCredential]
            = OAuthClient.defaultParkedCredentials,
        transport: @escaping Transport = OAuthClient.defaultTransport,
        now: @escaping @Sendable () -> Date = { Date() },
        tokenOverride: @escaping @Sendable () -> String? = { PacerPreferences.oauthTokenOverride() },
        desktop: DesktopOAuth = DesktopOAuth(),
        desktopEnabled: @escaping @Sendable () -> Bool = { PacerPreferences.desktopCredentialsEnabled() },
        heldStore: HeldCredentialStoring = EphemeralCredentialStore(),
        rejected: RejectedTokens = RejectedTokens(),
        desktopGate: DesktopReadGate = DesktopReadGate(),
        desktopKeyStore: DesktopKeyStoring = EphemeralDesktopKeyStore()
    ) {
        self.keychain = keychain
        self.parkedCredentials = parkedCredentials
        self.transport = transport
        self.now = now
        self.tokenOverride = tokenOverride
        self.desktop = desktop
        self.desktopEnabled = desktopEnabled
        self.heldStore = heldStore
        self.rejected = rejected
        self.desktopGate = desktopGate
        self.desktopKeyStore = desktopKeyStore
    }

    /// Production transport: `URLSession.shared.data(for:)` plus the
    /// HTTPURLResponse cast. Errors propagate as thrown.
    public static let defaultTransport: Transport = { request in
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            // Should be impossible against an `https://` URL, but typed
            // out so we never silently treat a non-HTTP response as
            // 200-OK.
            throw URLError(.badServerResponse)
        }
        return (data, http)
    }

    /// One round-trip against `/api/oauth/usage` using the auto-resolved
    /// credential (manual override → keychain → held → opted-in Desktop,
    /// freshest wins). Used by the Settings probe and any single-token
    /// caller. The multi-token poller uses `candidateCredentials()` +
    /// `fetchUsage(using:)` instead so it controls which budget it spends.
    public func fetchUsage() async -> Result<RateLimitSnapshot, OAuthClientError> {
        let credential: OAuthCredential
        let fromHeldStore: Bool
        switch resolveCredential() {
        case .success(let resolution):
            credential = resolution.credential
            fromHeldStore = resolution.fromHeldStore
        case .failure(let error):
            return .failure(error)
        }
        let result = await performFetch(credential: credential)
        // Preserve the single-token path's behavior: a 401 on the held
        // copy drops it so the next poll re-derives from the sources.
        if case .failure(.unauthorized) = result, fromHeldStore {
            heldStore.clear()
        }
        return result
    }

    /// One round-trip using a SPECIFIC credential, bypassing resolution.
    /// The multi-token poller calls this per lane so it controls exactly
    /// which token — and thus which independent rate-limit budget — each
    /// poll spends. A 401 rejects the token process-wide (so lane
    /// selection won't re-pick it) but never touches the held store;
    /// lane lifecycle is the poller's job.
    public func fetchUsage(using credential: OAuthCredential) async -> Result<RateLimitSnapshot, OAuthClientError> {
        await performFetch(credential: credential)
    }

    /// The shared HTTP round-trip: build → send → status-branch → decode.
    /// On 401 it rejects the token; held-store cleanup is left to the
    /// caller so the specific-token path doesn't disturb resolution state.
    private func performFetch(credential: OAuthCredential) async -> Result<RateLimitSnapshot, OAuthClientError> {
        let request = Self.usageRequest(url: Self.endpoint, credential: credential)

        // URLSession.data is task-cancellable so a poller stop
        // propagates here cleanly.
        let data: Data
        let response: HTTPURLResponse
        do {
            (data, response) = try await transport(request)
        } catch {
            return .failure(.transport(underlying: error))
        }

        let body = String(data: data, encoding: .utf8) ?? "<non-UTF8 body, \(data.count) bytes>"
        switch response.statusCode {
        case 200..<300:
            break // fall through to decode
        case 401:
            // This token is bad. Blocklist it so resolution / lane
            // selection falls through to the next candidate.
            rejected.reject(credential.accessToken)
            return .failure(.unauthorized(body: truncate(body, max: 200)))
        case 429:
            return .failure(.rateLimited(
                retryAfter: parseRetryAfter(response.value(forHTTPHeaderField: "Retry-After"))
            ))
        default:
            return .failure(.http(status: response.statusCode, body: truncate(body, max: 200)))
        }

        // Same-account guard input: the account this response belongs to.
        let orgId = response.value(forHTTPHeaderField: "anthropic-organization-id")

        // Decode. We tolerate either window being missing/null and
        // tolerate `resets_at: null`. Only a wholly-broken shape is a
        // hard failure.
        let snapshot: RateLimitSnapshot
        do {
            snapshot = try decode(body: data, sampledAt: now(), organizationId: orgId)
        } catch {
            return .failure(.responseSchemaMismatch(error.localizedDescription))
        }
        return .success(snapshot)
    }

    /// A GET of the usage endpoint at `url` with `credential`: the headers
    /// every read of it sends, the poll's and the limit-resets read's alike.
    static func usageRequest(url: URL, credential: OAuthCredential) -> URLRequest {
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("Bearer \(credential.accessToken)", forHTTPHeaderField: "Authorization")
        request.setValue(Self.betaHeader, forHTTPHeaderField: "anthropic-beta")
        request.setValue(Self.userAgent, forHTTPHeaderField: "User-Agent")
        // Be explicit — the server defaults to JSON, but locking it in
        // makes proxies and CDNs less likely to vary the response.
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        return request
    }

    /// One read of the usage endpoint as Claude Code asks it for an
    /// account's limit resets (`LimitResetsProbe`, #594): the same request as
    /// a poll but for the URL's two extra query items.
    ///
    /// Apart from the poll on purpose. Nothing here decodes a snapshot,
    /// and a 401 does not reject the token: whether a token is dead is the
    /// poll's to find. Any status comes back as an answer; only a transport
    /// failure has none.
    public func fetchLimitResets(using credential: OAuthCredential) async -> LimitResetsProbe.Answer {
        var request = Self.usageRequest(url: LimitResetsProbe.url, credential: credential)
        // The poller's loop waits on this before its next poll.
        request.timeoutInterval = LimitResetsProbe.timeout
        do {
            let (data, response) = try await transport(request)
            return LimitResetsProbe.Answer(
                status: response.statusCode, body: data,
                organizationId: response.value(forHTTPHeaderField: "anthropic-organization-id"))
        } catch {
            return LimitResetsProbe.Answer(status: nil, body: Data())
        }
    }

    #if DEBUG
    /// Send the one request that uses a limit reset (`LimitResetTriggers`,
    /// #594). **Debug builds only**, and called from exactly one place:
    /// `OAuthPoller.readRedeemTrigger`, after every guard there.
    ///
    /// One call of the transport and nothing around it: no retry, no token
    /// refresh, no second attempt on a timeout or a 401. Any status comes
    /// back as an answer; a transport failure has none.
    func sendLimitResetRedemption(_ request: URLRequest) async -> LimitResetsProbe.Answer {
        do {
            let (data, response) = try await transport(request)
            return LimitResetsProbe.Answer(status: response.statusCode, body: data)
        } catch {
            return LimitResetsProbe.Answer(status: nil, body: Data())
        }
    }
    #endif

    /// All usable (non-expired, non-rejected) candidate credentials for
    /// polling, de-duplicated by access token, freshest first, each
    /// tagged with its source. The multi-token poller unions these into
    /// its persistent lane set.
    ///
    /// Reads Claude Code's keychain (silent) and, for opted-in Claude
    /// Desktop, decrypts its token cache with our CACHED AES key — so no
    /// prompt-risking keychain read unless that key has gone stale (see
    /// `resolveDesktopTokens`). A manual override, when set, is the sole
    /// candidate.
    ///
    /// - Parameter cachedDesktopTokens: the Desktop-origin tokens the
    ///   caller (the poller) already holds, used only to decide the Desktop
    ///   escalation.
    /// - Parameter allowDesktopKeyRead: false keeps this read silent whatever
    ///   state Desktop is in: the `Claude Safe Storage` step (layer 3 of
    ///   `resolveDesktopTokens`) is skipped and the cached tokens stand. For a
    ///   caller that may run every minute, where a declined prompt would
    ///   otherwise come straight back.
    public func candidateCredentials(cachedDesktopTokens: [OAuthCredential] = [],
                                     allowDesktopKeyRead: Bool = true) -> [CredentialCandidate] {
        // Manually-added tokens are no longer a "sole override" that
        // replaces auto-discovery — they live in the poller's pool as
        // `.override` lanes and are seeded from there, so here we only
        // gather the live sources and let them union into the pool.
        let referenceNow = now()
        let usable: (OAuthCredential) -> Bool = { [rejected] cred in
            !rejected.isRejected(cred.accessToken)
                && (cred.expiresAt == nil || cred.expiresAt! >= referenceNow)
        }
        var out: [CredentialCandidate] = []
        var seen = Set<String>()
        func add(_ cred: OAuthCredential, _ source: CredentialCandidate.Source) {
            guard usable(cred), !seen.contains(cred.accessToken) else { return }
            seen.insert(cred.accessToken)
            out.append(CredentialCandidate(credential: cred, source: source))
        }

        // Order matters for the source LABEL of a token that appears in
        // more than one place: a live source (Claude Code keychain /
        // Claude Desktop) wins over our held copy, so a token is shown by
        // where it actually lives. "Saved by Pacer" then surfaces only for
        // a genuine survivor — a token we still hold that no live source
        // has anymore (e.g. after logout) — which is exactly the case the
        // held store exists to cover.
        if case .success(let c) = keychain.read() { add(c, .keychain) }
        // Parked logins. Deliberately after the live keychain read, so a token
        // that is both live and stashed is labelled by where it actually lives.
        // `seen` then keeps the duplicate out.
        for cred in parkedCredentials() { add(cred, .parked) }
        if desktopEnabled() {
            let (tokens, newKey) = resolveDesktopTokens(cachedDesktop: cachedDesktopTokens,
                                                             allowKeyRead: allowDesktopKeyRead,
                                                             now: referenceNow)
            if let newKey { desktopKeyStore.save(newKey) }
            for c in tokens { add(c, .desktop) }
        }
        if let held = heldStore.load() { add(held, .held) }

        // Freshest first (nil expiry sorts as "never expires" ⇒ leads);
        // ties broken by token so the ordering is deterministic.
        return out.sorted {
            let a = $0.credential.expiresAt ?? .distantFuture
            let b = $1.credential.expiresAt ?? .distantFuture
            return a != b ? a > b : $0.credential.accessToken < $1.credential.accessToken
        }
    }

    /// Every parked credential: session profiles' items and, unless turned
    /// off in Settings, an account switcher's saved logins. Listing cannot
    /// prompt, an unchanged item is not re-read, and a failed read stops that
    /// kind for the session. See `ParkedCredentialStore`.
    public static let defaultParkedCredentials: @Sendable () -> [OAuthCredential] = {
        // Never in tests. Twenty test sites build an `OAuthClient` with a fully
        // mocked keychain and would otherwise have scanned the developer's real
        // one and shelled out to `security` per hit — which is both a side
        // effect on somebody's machine and, on a locked keychain, a password
        // prompt in the middle of a test run.
        guard !PacerPreferences.isTestProcess else { return [] }
        return ParkedCredentialStore.shared.credentials()
    }

    /// Resolve Claude Desktop's tokens with the layered fallback that keeps
    /// us off the `Claude Safe Storage` prompt:
    ///   1. Decrypt the current `config.json` with our **cached AES key**
    ///      (file read + AES only — no keychain, no prompt). Because the
    ///      key is stable for the install's life, this succeeds ~always and
    ///      also picks up any freshly-rotated tokens.
    ///   2. If the cached key can't decrypt it (⇒ the key rotated, e.g. a
    ///      Desktop reinstall) but we still hold working Desktop tokens,
    ///      keep using those and DEFER the prompt.
    ///   3. Only when the cached key is stale **and** no cached Desktop
    ///      token still works do we re-read `Claude Safe Storage` (the one
    ///      prompt-risking step), caching the fresh key.
    /// Returns the tokens plus a new key to persist (nil unless step 3 read
    /// one).
    private func resolveDesktopTokens(
        cachedDesktop: [OAuthCredential],
        allowKeyRead: Bool = true,
        now: Date
    ) -> (tokens: [OAuthCredential], newKey: Data?) {
        let working = { cachedDesktop.filter { $0.expiresAt == nil || $0.expiresAt! >= now } }
        guard let blobs = desktop.readCacheBlobs(), !blobs.isEmpty else {
            return (working(), nil)   // Desktop not installed — keep cached
        }
        // Layer 1: cached key (no prompt).
        if let cachedKey = desktopKeyStore.load() {
            let creds = desktop.profileCredentials(fromBlobs: blobs, keyPassword: cachedKey)
            if !creds.isEmpty { return (creds, nil) }
            // Layer 2: cached key stale, but working cached tokens remain.
            let stillWorking = working()
            if !stillWorking.isEmpty { return (stillWorking, nil) }
        }
        // Layer 3 (or first-ever read): the only prompt-risking step.
        guard allowKeyRead else { return (working(), nil) }
        guard case .success(let key) = desktop.readKey() else {
            CredentialTelemetry.noteOnce("desktop", "key_unreadable")
            return (working(), nil)
        }
        let creds = desktop.profileCredentials(fromBlobs: blobs, keyPassword: key)
        return creds.isEmpty ? (working(), nil) : (creds, key)
    }

    // MARK: - Credential resolution

    /// Resolve which token to send, and whether it came from our held store.
    ///
    /// Fast path: a comfortably-valid, non-rejected held token is used
    /// directly — no read of Claude's keychain / Desktop store. Slow path
    /// (no held token, near expiry, or rejected): gather candidates from the
    /// sources (Claude Code keychain + opted-in Desktop) plus the held token
    /// as a fallback, use the freshest non-expired non-rejected one, and
    /// cache it. So we touch Claude's stores about once per token lifetime,
    /// and a still-valid held token keeps us alive even if the user logged
    /// out of Claude Code / removed Desktop.
    private func resolveCredential() -> Result<(credential: OAuthCredential, fromHeldStore: Bool), OAuthClientError> {
        // Manual override wins outright and is never cached.
        if let override = tokenOverride() {
            return .success((OAuthCredential(accessToken: override, expiresAt: nil, subscriptionType: nil), false))
        }

        let referenceNow = now()
        let held = heldStore.load()

        // Fast path: a comfortably-valid held token is served directly,
        // without touching Claude's stores.
        // `isCurrentStoredShape` is part of the condition, not an
        // afterthought: a blob written before a field existed serves a valid
        // token forever and would never learn the field. Failing it drops to
        // the slow path exactly once, because the rewrite below stamps the
        // current version whether or not the sources had anything to add.
        if let held, !rejected.isRejected(held.accessToken), held.isCurrentStoredShape,
           let expiresAt = held.expiresAt,
           expiresAt >= referenceNow.addingTimeInterval(Self.refreshLeadTime) {
            return .success((held, true))
        }

        // Slow path: read the sources. The Claude Code keychain read is
        // silent (apple-tool: partition), so we always do it; the held token
        // competes too, serving as the fallback when the sources are
        // unreadable (logged out / Desktop removed).
        var candidates: [OAuthCredential] = []
        var keychainError: OAuthClientError?
        switch keychain.read() {
        case .success(let c):                    candidates.append(c)
        case .failure(.notFound):                keychainError = .credentialsNotFound
        case .failure(.accessDenied):            keychainError = .keychainAccessDenied
        case .failure(.malformedJSON(let u)):    keychainError = .keychainMalformed(u)
        case .failure(.unexpectedStatus(let s)): keychainError = .keychainStatus(s)
        }
        if let held { candidates.append(held) }

        // Claude Desktop's `Claude Safe Storage` item is NOT in the
        // `apple-tool:` partition the `security` CLI reads silently, so each
        // read can pop a macOS approval prompt that "Always Allow" won't
        // reliably persist for a foreign app's item. The failure mode this
        // guards against: when Claude Code's token goes stale and isn't
        // refreshed into the keychain, resolution drops to this slow path on
        // EVERY poll — and reading Desktop here unconditionally re-prompts
        // every few minutes. Two conditions keep the read rare: (1) skip it
        // when we already hold a usable token, and (2) read only when
        // Desktop's token file has actually changed since we last read it —
        // re-reading an unchanged file just re-derives the same credential (or
        // re-fails the same way) and re-prompts for nothing. So we read once,
        // then stay quiet until Desktop writes a new token.
        let usable: (OAuthCredential) -> Bool = { [rejected] cred in
            !rejected.isRejected(cred.accessToken)
                && (cred.expiresAt == nil || cred.expiresAt! >= referenceNow)
        }
        if desktopEnabled(), !candidates.contains(where: usable) {
            let fingerprint = desktop.cacheFingerprint()
            if desktopGate.shouldRead(fingerprint: fingerprint) {
                desktopGate.record(fingerprint: fingerprint)
                switch desktop.readAll() {
                case .success(let creds): candidates.append(contentsOf: creds)
                // Gated by the fingerprint above, so this tallies a changed
                // cache that still would not read, not every poll.
                case .failure(let error): CredentialTelemetry.note("desktop", error.telemetryKind)
                }
            }
        }

        let usableCandidates = candidates.filter(usable)
        // Deterministic freshest-wins: latest expiry, ties broken by token.
        let best = usableCandidates.sorted {
            let a = $0.expiresAt ?? .distantFuture
            let b = $1.expiresAt ?? .distantFuture
            return a != b ? a > b : $0.accessToken < $1.accessToken
        }.first

        if let best {
            // Rewrite on a changed token *or* an outdated stored shape — the
            // second is how a newly-read field actually reaches the cache,
            // since re-reading the same token would otherwise change nothing.
            if best.accessToken != held?.accessToken || held?.isCurrentStoredShape != true {
                heldStore.save(best.stampedAsCurrent)
            }
            return .success((best, best.accessToken == held?.accessToken))
        }
        if let newestExpiry = candidates.compactMap({ $0.expiresAt }).max() {
            // Everything readable is expired — report the latest expiry
            // (Claude Code refreshes its token on next use).
            return .failure(.tokenExpired(at: newestExpiry))
        }
        return .failure(keychainError ?? .credentialsNotFound)
    }

    // MARK: - Decode

    private struct DecodeError: Error { let detail: String }

    /// Test hook onto the otherwise-private decode: lets a raw endpoint
    /// body be exercised end-to-end (windows + `limits[]`) without a
    /// keychain/transport round-trip. No instance state is consulted by
    /// `decode`, so a throwaway client is fine.
    static func decodeForTesting(body: Data, sampledAt: Date, organizationId: String? = nil) throws -> RateLimitSnapshot {
        try OAuthClient().decode(body: body, sampledAt: sampledAt, organizationId: organizationId)
    }

    private func decode(body: Data, sampledAt: Date, organizationId: String? = nil) throws -> RateLimitSnapshot {
        guard let top = try JSONSerialization.jsonObject(with: body) as? [String: Any] else {
            throw DecodeError(detail: "top level was not a JSON object")
        }
        // The endpoint also returns seven_day_opus, seven_day_sonnet,
        // and a handful of internal-codename fields we deliberately
        // ignore. `extra_usage` is the one extra field worth surfacing
        // — Max-plan users can exceed quota at metered rates and want
        // to see that spend.
        // `limits[]` is the newer scoped/extensible window representation
        // (per-model weekly windows, severity, is_active). Parsed fully
        // dynamically — see `UsageLimit.parse` — so new models/kinds/groups
        // flow through with no code change. Tolerant: a bad item is
        // dropped, never fails the whole decode.
        let limits = UsageLimit.parse(top["limits"])
        // Format drift: a limits[] kind this Mac has never seen. Reported
        // once per kind per Mac (`FormatDrift`), so a poll a minute costs a
        // set lookup per limit.
        for kind in Set(limits.map(\.kind)) { FormatDrift.noteUsageEndpointKind(kind) }
        // A window that used to arrive and no longer does.
        for key in ["five_hour", "seven_day"] where top[key] == nil {
            if FormatDrift.firstSighting("window_missing", key) {
                Telemetry.count("format.usage_endpoint",
                                attributes: ["kind": .string(key), "change": .string("window_missing")])
            }
        }
        return RateLimitSnapshot(
            sampledAt: sampledAt,
            fiveHour: decodeWindow(top["five_hour"]),
            sevenDay: decodeWindow(top["seven_day"]),
            extraUsageCents: Self.decodeExtraUsage(top["extra_usage"]),
            organizationId: organizationId,
            limits: limits
        )
    }

    /// Parse `extra_usage`. Shape is undocumented — be tolerant. We
    /// accept:
    /// - a number (treated as cents, matching `usage_cents` convention)
    /// - a dict with `amount_cents` / `cents` (number, cents)
    /// - a dict with `amount` / `usd` (number, dollars → cents)
    /// Anything else returns nil, in which case the dashboard chip
    /// stays hidden. Defensive parse beats throwing a decode error
    /// for an optional field.
    static func decodeExtraUsage(_ raw: Any?) -> Int? {
        if let n = numericValue(raw) {
            return Int(n.rounded())
        }
        guard let dict = raw as? [String: Any] else { return nil }
        if let cents = numericValue(dict["amount_cents"]) ?? numericValue(dict["cents"]) {
            return Int(cents.rounded())
        }
        if let dollars = numericValue(dict["amount"]) ?? numericValue(dict["usd"]) {
            return Int((dollars * 100).rounded())
        }
        return nil
    }

    /// Coerce JSON numeric variants (`Double` / `Int` / `NSNumber`) to
    /// a single Double. Strings are deliberately not accepted —
    /// Anthropic's other numeric fields are emitted as numbers, so
    /// receiving a string is a schema change we want to surface as
    /// nil rather than silently parse.
    private static func numericValue(_ raw: Any?) -> Double? {
        if let v = raw as? Double { return v }
        if let v = raw as? Int { return Double(v) }
        if let v = raw as? NSNumber { return v.doubleValue }
        return nil
    }

    private func decodeWindow(_ raw: Any?) -> RateLimitWindow? {
        guard let dict = raw as? [String: Any] else { return nil }
        // Server documents `utilization` as a number 0–100. Accept
        // Double/Int/NSNumber. Anything else is a server-side schema
        // change worth surfacing — return nil so the caller treats
        // this window as "missing this poll" rather than persisting
        // a wrong value.
        let utilization: Double
        if let v = dict["utilization"] as? Double {
            utilization = v
        } else if let v = dict["utilization"] as? Int {
            utilization = Double(v)
        } else if let v = (dict["utilization"] as? NSNumber)?.doubleValue {
            utilization = v
        } else {
            return nil
        }

        // resets_at: ISO-8601, may be empty string or absent. Empty
        // and unparseable both map to nil.
        var resetsAt: Date?
        if let s = dict["resets_at"] as? String, !s.isEmpty {
            resetsAt = parseOAuthISO8601(s)
        }
        return RateLimitWindow(usedPercentage: utilization, resetsAt: resetsAt)
    }
}

// MARK: - Header parsing

/// Honors both forms RFC 7231 allows: integer-seconds and HTTP-date.
/// Returns nil for empty/unparseable values so the caller can fall
/// back to its own backoff schedule.
func parseRetryAfter(_ raw: String?) -> TimeInterval? {
    guard let raw = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty else {
        return nil
    }
    if let seconds = Double(raw), seconds >= 0 {
        return seconds
    }
    // HTTP-date form: e.g. "Wed, 21 Oct 2026 07:28:00 GMT"
    if let date = httpDateFormatter.date(from: raw) {
        let interval = date.timeIntervalSinceNow
        return interval > 0 ? interval : 0
    }
    return nil
}

/// RFC 7231 IMF-fixdate. Locale-pinned to en_US_POSIX so a user with
/// a non-English locale doesn't break header parsing. `DateFormatter`
/// is now Sendable (Apple finalized this in macOS 14), so no unsafe
/// annotation needed.
private let httpDateFormatter: DateFormatter = {
    let f = DateFormatter()
    f.locale = Locale(identifier: "en_US_POSIX")
    f.timeZone = TimeZone(identifier: "GMT")
    f.dateFormat = "EEE, dd MMM yyyy HH:mm:ss zzz"
    return f
}()

/// Two static ISO-8601 parsers, one with fractional seconds, one without.
/// `ISO8601DateFormatter` isn't Sendable but Apple documents `.date(from:)`
/// as thread-safe — same pattern as `ScanCoordinator.ISO8601DateFormatter.shared`.
/// Anthropic's `resets_at` has historically been the no-fractional shape
/// ("2026-05-06T17:30:00Z"); we try plain first, then fall back so a
/// future change to include milliseconds doesn't break parsing.
nonisolated(unsafe) private let plainISO8601: ISO8601DateFormatter = {
    let f = ISO8601DateFormatter()
    f.formatOptions = [.withInternetDateTime]
    return f
}()
nonisolated(unsafe) private let fractionalISO8601: ISO8601DateFormatter = {
    let f = ISO8601DateFormatter()
    f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    return f
}()

func parseOAuthISO8601(_ s: String) -> Date? {
    plainISO8601.date(from: s) ?? fractionalISO8601.date(from: s)
}

private func truncate(_ s: String, max: Int) -> String {
    s.count <= max ? s : String(s.prefix(max)) + "..."
}
