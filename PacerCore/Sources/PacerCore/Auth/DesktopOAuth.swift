import Foundation
import CommonCrypto
import CryptoKit

/// Errors from `DesktopOAuth.read()`. Distinct from `KeychainOAuthError`
/// because the failure modes differ — Desktop stores its token encrypted,
/// so there's a decrypt step and a "no usable token in the cache" case.
public enum DesktopOAuthError: Error, Sendable, Equatable {
    /// No install has a `config.json` — Claude Desktop isn't installed / has
    /// never signed in on this machine.
    case configNotFound
    /// Couldn't read the `Claude Safe Storage` AES key from the keychain
    /// (item absent / spawn failure / unexpected status).
    case keychainKeyUnavailable(OSStatus)
    /// The keychain approval was declined, or we ran in a non-UI context.
    /// Recoverable by approving the one-time prompt in the foreground app.
    case keychainAccessDenied
    /// The key read succeeded but decryption of every cache blob failed —
    /// almost certainly an Electron `safeStorage` format change worth
    /// investigating before suppressing.
    case decryptFailed(String)
    /// Decrypted fine, but no entry carried a `user:profile` token — which
    /// is the scope `/api/oauth/usage` requires. (A Desktop install that
    /// only ever did inference could in principle land here.)
    case noProfileToken
}

/// Reads Claude Desktop's OAuth credential out of its Electron
/// `safeStorage`-encrypted token cache, so Pacer keeps working for users
/// who use Claude Desktop / general chat rather than the Claude Code CLI.
///
/// ## Where it lives (verified live on macOS)
///
///   - Keychain item `Claude Safe Storage` / account `Claude Key` holds an
///     AES key (an ASCII base64 string, used as the PBKDF2 password as-is).
///   - `~/Library/Application Support/Claude/config.json` holds the
///     encrypted token cache under `oauth:tokenCache` (and `…CacheV2`),
///     each value being `base64("v10" + AES-128-CBC ciphertext)`.
///   - Decrypted, the cache is a dict keyed by
///     `<client_id>:<account>:<host>:<space-separated scopes>`; each value
///     is `{ token, refreshToken, expiresAt(ms), subscriptionType, … }`.
///     Entries whose scopes include `user:profile` work against
///     `/api/oauth/usage`; we pick the freshest such token.
///
/// ## safeStorage decryption (Chromium OSCrypt, macOS)
///
/// AES-128-CBC, key = PBKDF2-HMAC-SHA1(keychain-password, salt "saltysalt",
/// 1003 rounds, 16 bytes), IV = 16 × 0x20, PKCS#7 padding, after stripping
/// the 3-byte `v10` prefix. All constants are Chromium's.
///
/// ## Safety
///
/// Strictly read-only: Pacer never writes `config.json` and never refreshes
/// Desktop's token, so it can't rotate the shared refresh token or disturb
/// the Desktop session. Gated behind an explicit opt-in (the first read
/// triggers the one-time `Claude Safe Storage` keychain approval).
public struct DesktopOAuth: Sendable {

    public static let keychainService = "Claude Safe Storage"
    public static let keychainAccount = "Claude Key"

    /// Returns the safeStorage key password bytes (the ASCII base64 string,
    /// trailing newline stripped), or a typed error. Injected for tests.
    public typealias KeyReader = @Sendable () -> Result<Data, DesktopOAuthError>
    /// Returns the encrypted cache blobs from config.json, or nil when the
    /// config file is absent (Desktop not installed). An empty array means
    /// the file exists but carries no token cache. Injected for tests.
    public typealias CacheReader = @Sendable () -> [String]?

    private let keyReader: KeyReader
    private let cacheReader: CacheReader

    public init(
        keyReader: @escaping KeyReader = DesktopOAuth.defaultKeyReader,
        cacheReader: @escaping CacheReader = DesktopOAuth.defaultCacheReader
    ) {
        self.keyReader = keyReader
        self.cacheReader = cacheReader
    }

    /// Whether any Claude Desktop install has a token cache worth reading —
    /// a cheap file-only check (`config.json` present with an `oauth:tokenCache*`
    /// field). Does NOT touch the keychain, so it never triggers a prompt;
    /// used to decide whether to surface the enablement nudge.
    public static var isClaudeDesktopAvailable: Bool {
        defaultCacheReader()?.isEmpty == false
    }

    // MARK: - Read

    /// Resolve the freshest `user:profile` credential from Claude Desktop.
    public func read() -> Result<OAuthCredential, DesktopOAuthError> {
        readAll().map { $0[0] }   // readAll guarantees a non-empty array on success
    }

    /// All `user:profile` credentials in the cache, freshest first. Lets the
    /// resolver fall through to the next-freshest if its first pick is
    /// rejected (the cache can hold several tokens at different expiries).
    public func readAll() -> Result<[OAuthCredential], DesktopOAuthError> {
        switch decryptedCaches() {
        case .failure(let e):
            return .failure(e)
        case .success(let caches):
            let creds = Self.profileCredentials(caches: caches)
            return creds.isEmpty ? .failure(.noProfileToken) : .success(creds)
        }
    }

    // MARK: - Layered read (cached-key path)

    /// The encrypted cache blobs from `config.json` — a file-only read, no
    /// keychain, so it never prompts. nil when Desktop isn't installed.
    public func readCacheBlobs() -> [String]? {
        cacheReader()
    }

    /// Read the `Claude Safe Storage` AES key. THIS is the only
    /// prompt-risking step (a foreign-app keychain item), so callers gate
    /// it behind the cached-key fast path.
    public func readKey() -> Result<Data, DesktopOAuthError> {
        keyReader()
    }

    /// Decrypt the given blobs with a SPECIFIC key and return the
    /// `user:profile` credentials, freshest first. Empty when the key
    /// can't decrypt them (⇒ the key rotated, e.g. a Desktop reinstall) or
    /// nothing carries a profile token. No keychain access, so no prompt.
    ///
    /// A blob the key cannot decrypt is skipped rather than failing the rest:
    /// the blobs come from every install (#295), and an install keeping its
    /// own key would otherwise hide the others' tokens.
    public func profileCredentials(fromBlobs blobs: [String], keyPassword: Data) -> [OAuthCredential] {
        let caches = blobs.compactMap { blob -> [String: Any]? in
            guard let plain = Self.decrypt(blobBase64: blob, keyPassword: keyPassword) else { return nil }
            return try? JSONSerialization.jsonObject(with: plain) as? [String: Any]
        }
        guard !caches.isEmpty else { return [] }
        return Self.profileCredentials(caches: caches)
    }

    /// Read + decrypt every cache blob. Shared by `read()` / `readAll()`.
    private func decryptedCaches() -> Result<[[String: Any]], DesktopOAuthError> {
        guard let blobs = cacheReader() else { return .failure(.configNotFound) }
        if blobs.isEmpty { return .failure(.noProfileToken) }

        let keyPassword: Data
        switch keyReader() {
        case .success(let k): keyPassword = k
        case .failure(let e): return .failure(e)
        }

        let caches = blobs.compactMap { blob -> [String: Any]? in
            guard let plain = Self.decrypt(blobBase64: blob, keyPassword: keyPassword) else { return nil }
            return try? JSONSerialization.jsonObject(with: plain) as? [String: Any]
        }
        guard !caches.isEmpty else {
            return .failure(.decryptFailed("no cache blob decrypted to JSON"))
        }
        return .success(caches)
    }

    // MARK: - Selection (pure, unit-tested)

    /// All `user:profile`-scoped credentials, freshest first. Expiry isn't
    /// filtered here — `OAuthClient` is the single expiry authority and
    /// compares Desktop against the keychain token. Deterministic: sorted by
    /// expiry descending, ties broken by the (stable) cache key, so the same
    /// cache always yields the same order.
    static func profileCredentials(cache: [String: Any]) -> [OAuthCredential] {
        profileCredentials(caches: [cache])
    }

    /// The same over several decrypted caches — each install's, and each
    /// config's `tokenCache` and `…V2` — without merging them by key first.
    /// The key names client, account, host and scopes, so two installs signed
    /// into one account share one; merging would keep one install's token and
    /// lose the other's, and each token is a separate budget. A token present
    /// twice is listed once.
    static func profileCredentials(caches: [[String: Any]]) -> [OAuthCredential] {
        var rows: [(key: String, expiry: Date, cred: OAuthCredential)] = []
        var seen = Set<String>()
        for (key, value) in caches.flatMap({ $0 }) {
            guard key.contains("user:profile"),
                  let entry = value as? [String: Any],
                  let token = entry["token"] as? String, !token.isEmpty,
                  seen.insert(token).inserted
            else { continue }
            let expiresAt = (entry["expiresAt"] as? NSNumber)
                .map { Date(timeIntervalSince1970: $0.doubleValue / 1000) }
            let cred = OAuthCredential(
                accessToken: token,
                expiresAt: expiresAt,
                refreshToken: entry["refreshToken"] as? String,
                subscriptionType: entry["subscriptionType"] as? String,
                rateLimitTier: entry["rateLimitTier"] as? String,
                desktopLogin: loginIdentity(cacheKey: key)
            )
            // A missing expiry sorts as "never expires" so it leads.
            rows.append((key, expiresAt ?? .distantFuture, cred))
        }
        rows.sort {
            $0.expiry != $1.expiry ? $0.expiry > $1.expiry
                : $0.key != $1.key ? $0.key < $1.key : $0.cred.accessToken < $1.cred.accessToken
        }
        return rows.map(\.cred)
    }

    /// An opaque, stable name for the Desktop login a cache entry belongs to
    /// (`OAuthCredential.desktopLogin`, #482): a hash of the key's first two
    /// fields, the OAuth client and the account. nil for a key without both.
    ///
    /// Desktop writes every token a login is issued under that login's key,
    /// replacing the one before, so a fresh token has the same name as the
    /// token it replaced, and two tokens with one name belong to one account.
    /// The host and the scopes (the rest of the key; the host has colons of
    /// its own) are left out: neither says whose token it is, and a Desktop
    /// update that changed the scopes it asks for would otherwise rename the
    /// login. Hashed so the account's id is not kept beside the token in
    /// Pacer's token pool.
    static func loginIdentity(cacheKey: String) -> String? {
        let fields = cacheKey.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
        guard fields.count >= 2, !fields[0].isEmpty, !fields[1].isEmpty else { return nil }
        let digest = SHA256.hash(data: Data("\(fields[0]):\(fields[1])".utf8))
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// Convenience: the single freshest `user:profile` credential. `nil` when
    /// no entry carries `user:profile`.
    static func freshestProfileCredential(cache: [String: Any]) -> OAuthCredential? {
        profileCredentials(cache: cache).first
    }

    // MARK: - Decryption (pure, unit-tested via round-trip)

    /// Decrypt one `base64("v10" + ciphertext)` blob. `nil` on any failure
    /// (bad base64, missing prefix, KDF/cipher error) so callers skip it.
    static func decrypt(blobBase64: String, keyPassword: Data) -> Data? {
        guard let raw = Data(base64Encoded: blobBase64.trimmingCharacters(in: .whitespacesAndNewlines)),
              raw.count > 3,
              raw.prefix(3) == Data("v10".utf8)
        else { return nil }
        let ciphertext = raw.subdata(in: 3..<raw.count)
        guard let key = pbkdf2SHA1(password: keyPassword, salt: Data("saltysalt".utf8),
                                   rounds: 1003, keyLength: kCCKeySizeAES128)
        else { return nil }
        let iv = Data(repeating: 0x20, count: kCCBlockSizeAES128)
        return aes128CBCDecrypt(ciphertext: ciphertext, key: key, iv: iv)
    }

    static func pbkdf2SHA1(password: Data, salt: Data, rounds: Int, keyLength: Int) -> Data? {
        var derived = Data(count: keyLength)
        let status = derived.withUnsafeMutableBytes { derivedPtr in
            salt.withUnsafeBytes { saltPtr in
                password.withUnsafeBytes { pwPtr in
                    CCKeyDerivationPBKDF(
                        CCPBKDFAlgorithm(kCCPBKDF2),
                        pwPtr.bindMemory(to: Int8.self).baseAddress, password.count,
                        saltPtr.bindMemory(to: UInt8.self).baseAddress, salt.count,
                        CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA1),
                        UInt32(rounds),
                        derivedPtr.bindMemory(to: UInt8.self).baseAddress, keyLength
                    )
                }
            }
        }
        return status == kCCSuccess ? derived : nil
    }

    static func aes128CBCDecrypt(ciphertext: Data, key: Data, iv: Data) -> Data? {
        guard !ciphertext.isEmpty else { return nil }
        var out = Data(count: ciphertext.count + kCCBlockSizeAES128)
        var moved = 0
        let status = out.withUnsafeMutableBytes { outPtr in
            ciphertext.withUnsafeBytes { ctPtr in
                key.withUnsafeBytes { keyPtr in
                    iv.withUnsafeBytes { ivPtr in
                        CCCrypt(
                            CCOperation(kCCDecrypt),
                            CCAlgorithm(kCCAlgorithmAES),
                            CCOptions(kCCOptionPKCS7Padding),
                            keyPtr.baseAddress, key.count,
                            ivPtr.baseAddress,
                            ctPtr.baseAddress, ciphertext.count,
                            outPtr.baseAddress, outPtr.count,
                            &moved
                        )
                    }
                }
            }
        }
        guard status == kCCSuccess else { return nil }
        out.removeSubrange(moved..<out.count)
        return out
    }

    // MARK: - Production readers

    /// Reads the AES key from `Claude Safe Storage` / `Claude Key` via the
    /// shared `security` CLI. The value is an ASCII base64 string used
    /// as-is as the PBKDF2 password; we only strip the trailing newline the
    /// CLI appends.
    public static let defaultKeyReader: KeyReader = {
        switch SecurityCLI.findGenericPassword(service: keychainService, account: keychainAccount) {
        case .success(var data):
            while let last = data.last, last == 0x0A || last == 0x0D { data.removeLast() }
            return .success(data)
        case .failure(.notFound):
            return .failure(.keychainKeyUnavailable(OSStatus(errSecItemNotFound)))
        case .failure(.accessDenied):
            return .failure(.keychainAccessDenied)
        case .failure(.spawn(let s)), .failure(.status(let s)):
            return .failure(.keychainKeyUnavailable(s))
        }
    }

    /// Reads every install's `config.json` (#295) and returns their encrypted
    /// cache blobs. `nil` when no install has one (Desktop not installed); an
    /// empty array when they exist but carry no `oauth:tokenCache*` field.
    ///
    /// One key decrypts them all when the installs share the `Claude Safe
    /// Storage` item, which is the case for every multi-install tool seen:
    /// they launch the same app, whose Electron names the item after itself.
    /// So several installs still cost one keychain approval, not one each. An
    /// install that kept a key of its own would not decrypt with it; its blobs
    /// are skipped, never prompted for.
    public static let defaultCacheReader: CacheReader = {
        let files = DesktopSessionDirectory.shared.installs.map(\.tokenCacheFile)
        let found = files.compactMap { cacheBlobs(in: $0) }
        return found.isEmpty ? nil : found.flatMap { $0 }
    }

    /// One `config.json`'s encrypted cache blobs; nil when the file is absent
    /// or unreadable. File-only, so it never prompts.
    public static func cacheBlobs(in file: URL) -> [String]? {
        guard let data = try? Data(contentsOf: file),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }
        return ["oauth:tokenCache", "oauth:tokenCacheV2"].compactMap { obj[$0] as? String }
    }

    /// A cheap, prompt-free fingerprint of the on-disk token cache — a hash of
    /// the encrypted blobs from `config.json`, which change only when Desktop
    /// rotates its tokens. `nil` when the config is absent. Reads no keychain,
    /// so it never prompts; `OAuthClient` uses it to avoid re-reading (and
    /// re-prompting on) the keychain when Desktop's tokens haven't changed.
    public func cacheFingerprint() -> String? {
        guard let blobs = cacheReader() else { return nil }
        // hashValue is per-process-stable, which is all the gate needs (it
        // only ever compares fingerprints within one run), and it avoids
        // retaining the ciphertext.
        return String(blobs.joined(separator: "\u{0}").hashValue)
    }
}

/// Tracks the fingerprint of Claude Desktop's token cache at our last read of
/// its keychain item, so `OAuthClient` re-reads it — and risks re-popping the
/// macOS approval prompt — only when Desktop's tokens have actually changed.
///
/// Why this exists: the `Claude Safe Storage` item is owned by Claude Desktop,
/// and macOS does not reliably persist "Always Allow" for a foreign app's
/// item, so every read can re-prompt. Re-reading an unchanged token file would
/// just re-derive the same credential — so we read it once, then stay quiet
/// until the file changes (a token refresh) or the app restarts. This is the
/// backstop for the cases the held-token fast path can't cover (a Desktop
/// token that's been revoked and cleared from our held store).
public final class DesktopReadGate: @unchecked Sendable {
    private let lock = NSLock()
    private var lastFingerprint: String?

    public init() {}

    /// Whether to read Desktop's keychain, given the current cache
    /// fingerprint. Reads when we've never read or the cache changed since. A
    /// `nil` fingerprint (config unreadable) lets the attempt proceed — it
    /// short-circuits on `configNotFound` before touching the keychain, so it
    /// can't prompt anyway.
    func shouldRead(fingerprint: String?) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard let fingerprint else { return true }
        return fingerprint != lastFingerprint
    }

    /// Record the fingerprint we just read at. Success and a declined prompt
    /// both count — a decline shouldn't re-prompt every poll either; we wait
    /// for the cache to change (or an app restart) before asking again.
    func record(fingerprint: String?) {
        lock.lock(); lastFingerprint = fingerprint; lock.unlock()
    }
}
