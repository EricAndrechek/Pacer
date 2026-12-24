import Foundation

/// What people set up, to read and to change. `core/docs/settings.md` has every setting.
///
/// When one of the functions that change something returns, it is stored, is in every answer from
/// then on, and the daemon tells `/v1/changes` of it, so every view that shows it asks again.
/// When one throws, nothing was changed, but for `.noAnswer` and `.brokenOff`, after which nobody
/// here knows.
extension PacerClient {
    public func settings() async throws -> Settings {
        try await answer("/v1/settings")
    }

    /// Also of one that nobody said anything of: then `value` is what holds without.
    public func setting(_ name: SettingName) async throws -> Setting {
        try await answer(name.path)
    }

    /// With `inside`, only those whose own folder is this one or in it, or is like it where it has a
    /// `*` or `?`, as `collection.folders` would have them. Pairs and suggestions are always all.
    public func projects(inside folder: String? = nil) async throws -> Projects {
        try await answer("/v1/projects", [("inside", folder)])
    }

    public func collections() async throws -> Collections {
        try await answer("/v1/collections")
    }

    /// Replaces the value whole: for one that is yes or no, or a moment, and for a new one. An
    /// object that was there is changed with `change`, or its other fields are gone.
    @discardableResult
    public func set(_ name: SettingName, to value: JSON) async throws -> Setting {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let body = try? encoder.encode(value) else {
            // An amount that is not a number, which JSON cannot say.
            throw PacerClientError.refused("That is not a number.")
        }
        return try await answer(to: HTTPRequest(
            method: .put, path: name.path, body: String(decoding: body, as: UTF8.self)))
    }

    /// Changes fields of the value and keeps the others, those too that this app does not know:
    ///
    ///     try await daemon.change(.projectBudget(id)) { $0["day_usd"] = 20 }
    ///
    /// Where nobody said anything, `edit` gets what holds without, or no field at all.
    @discardableResult
    public func change(_ name: SettingName,
                       _ edit: @Sendable (inout [String: JSON]) -> Void) async throws -> Setting {
        var fields = try await setting(name).value?.object ?? [:]
        edit(&fields)
        return try await set(name, to: .object(fields))
    }

    /// Takes back what was said. What holds without it is in the answer.
    @discardableResult
    public func remove(_ name: SettingName) async throws -> Setting {
        try await answer(to: HTTPRequest(method: .delete, path: name.path))
    }
}

extension PacerClientError {
    /// Why a change was not made, in one sentence for the person who wanted it.
    public var whyNotSaved: String {
        switch self {
        case .away: "Pacer's engine is not running, so nothing was saved."
        case .busy: "Pacer's engine is busy and saved nothing. Try again in a moment."
        case .noAnswer, .brokenOff: "Pacer's engine stopped answering. Look whether it was saved."
        case .refused(let why): "Not saved: \(why)"
        case .unknownAccount: "Not saved: Pacer knows nothing of this account yet."
        case .notFound: "This Pacer's engine is older than the app and cannot save that."
        case .unreadable, .unexpected: "Pacer's engine said something the app does not understand."
        }
    }
}

/// `/v1/reports/carried`
private struct Carried: Decodable, Sendable {
    let carried: Bool
}

extension PacerClient {
    /// For the Mac app, once it has carried its own switches of what Pacer tells its makers into the
    /// settings, or found it had none (`core/docs/reports.md`, "In the Mac app"): until then its engine
    /// sends nothing, and shows both switches off where nobody turned them. Said again, it changes
    /// nothing.
    @discardableResult
    public func reportsCarried() async throws -> Bool {
        let answer: Carried = try await answer(to: HTTPRequest(method: .put, path: "/v1/reports/carried", body: ""))
        return answer.carried
    }
}
