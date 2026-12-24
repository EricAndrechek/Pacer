import Foundation
import Observation
import PacerClient

/// For the views, as SwiftUI has a `Settings` too.
public typealias SaidSettings = Settings

/// What somebody changes in Settings, on its way to the daemon.
///
/// A control shows the new value at once, and the daemon's again as soon as an answer has it or it
/// was refused. While a slider is pulled only its last place is written, one write after the other.
@MainActor
@Observable
public final class SettingEdits {
    private var mine: [SettingName: Mine] = [:]
    /// Why the last change of one was not made, in a sentence.
    private var troubles: [SettingName: String] = [:]
    @ObservationIgnored private let client: PacerClient
    /// Told of every switch that somebody turns.
    @ObservationIgnored private let turned: (SettingName, Bool) -> Void

    private struct Mine {
        /// Nil takes the setting away.
        var value: JSON?
        var isWriting = false
        /// Of the store, once it has the value.
        var revision: Int?
    }

    public init(client: PacerClient, turned: @escaping (SettingName, Bool) -> Void = { _, _ in }) {
        self.client = client
        self.turned = turned
    }

    /// What a control shows: `said` is the daemon's, as the store had it at `revision`.
    public func value(_ name: SettingName, said: JSON?, revision: Int?) -> JSON? {
        guard let mine = mine[name] else { return said }
        // Whatever was read since has it, or what was set after it.
        if let stored = mine.revision, let revision, revision >= stored { return said }
        return mine.value
    }

    public func value(_ name: SettingName, in settings: Settings?) -> JSON? {
        value(name, said: settings?[name]?.value, revision: settings?.revision)
    }

    /// Whether a switch is on: the setting itself, or its field `on`.
    public func isOn(_ name: SettingName, in settings: Settings?) -> Bool {
        let value = value(name, in: settings)
        return value?.bool ?? value?["on"]?.bool ?? false
    }

    public func turn(_ name: SettingName, _ on: Bool, in settings: Settings?) {
        turn(name, on, from: value(name, in: settings))
    }

    /// `shown` is what the control showed until now.
    public func turn(_ name: SettingName, _ on: Bool, from shown: JSON?) {
        turned(name, on)
        guard var fields = shown?.object else { return set(name, to: .bool(on)) }
        fields["on"] = .bool(on)
        set(name, to: .object(fields))
    }

    /// For a switch whose value is always an object with `on`, as `alert.estimates`: where nothing
    /// was said, `{"on":true}` and not a bare `true`, which the daemon would not take for it.
    public func turnField(_ name: SettingName, _ on: Bool, in settings: Settings?) {
        turned(name, on)
        change(name, in: settings) { $0["on"] = .bool(on) }
    }

    /// The first of these settings that could not be changed says why.
    public func trouble(of words: String...) -> String? {
        troubles.first { words.contains($0.key.word) }?.value
    }

    /// Replaces it whole. Nil takes it away, so that what holds without it holds again.
    public func set(_ name: SettingName, to value: JSON?) {
        troubles[name] = nil
        let isWriting = mine[name]?.isWriting ?? false
        mine[name] = Mine(value: value, isWriting: true)
        guard !isWriting else { return }
        Task { await write(name) }
    }

    /// Changes fields and keeps the others, those too that this app does not know.
    public func change(_ name: SettingName, in settings: Settings?, _ edit: (inout [String: JSON]) -> Void) {
        var fields = value(name, in: settings)?.object ?? [:]
        edit(&fields)
        set(name, to: .object(fields))
    }

    private func write(_ name: SettingName) async {
        while let next = mine[name], next.isWriting {
            do {
                let stored = if let value = next.value {
                    try await client.set(name, to: value)
                } else {
                    try await client.remove(name)
                }
                // Else another one came meanwhile.
                if mine[name]?.value == next.value {
                    mine[name] = Mine(value: next.value, revision: stored.revision ?? 0)
                }
            } catch {
                // What came meanwhile may well be taken.
                guard mine[name]?.value == next.value else { continue }
                troubles[name] = SetupTrouble(error).sentence
                mine[name] = nil
            }
        }
    }
}
