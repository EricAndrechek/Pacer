import Foundation

/// The name of a setting, and what it is about. `core/docs/settings.md` has every one there is,
/// and what its value holds.
public struct SettingName: Hashable, Sendable {
    public let word: String
    /// Part by part, and empty where there is one for everything.
    public let about: [String]

    public init(_ word: String, about: [String] = []) {
        self.word = word
        self.about = about
    }

    /// As the engine writes it in one text: each part after a `/`, with what is special in it quoted.
    public init?(key: String) {
        let parts = key.split(separator: "/", omittingEmptySubsequences: false).map { String($0).removingPercentEncoding }
        guard let word = parts.first ?? nil, !word.isEmpty, !parts.contains(nil) else { return nil }
        self.init(word, about: parts.dropFirst().compactMap { $0 })
    }

    /// What people said of two projects. It does not matter which one comes first.
    public static func projectPair(_ one: String, _ other: String) -> Self { .init("project.pair", about: [one, other]) }
    public static func projectColor(_ project: String) -> Self { .init("project.color", about: [project]) }
    public static func projectBudget(_ project: String) -> Self { .init("project.budget", about: [project]) }
    public static func collection(_ id: String) -> Self { .init("collection", about: [id]) }
    /// Of this computer.
    public static func collectionFolders(_ id: String) -> Self { .init("collection.folders", about: [id]) }

    /// `limit` is the `identity` of a window.
    public static func alertLimit(agent: String, limit: String) -> Self { .init("alert.limit", about: [agent, limit]) }
    public static func alertRule(_ id: String) -> Self { .init("alert.rule", about: [id]) }
    public static let alertDayCost = Self("alert.day_cost")
    public static let alertReset = Self("alert.reset")
    public static let alertEarlyReset = Self("alert.early_reset")
    public static let alertDaySummary = Self("alert.day_summary")
    /// Whether `alert.limit` is judged on the live estimate between two readings too, as
    /// `{"on":true}`. Off where nothing was said.
    public static let alertEstimates = Self("alert.estimates")
    /// The notices of every account whose login ends within three days, or that was signed out.
    public static let alertLogin = Self("alert.login")
    /// Whether this computer says any alert.
    public static let alertsOn = Self("alerts.on")
    /// `account` is nil where nobody knows whose the limit is.
    public static func alertsMutedUntil(agent: String, account: String?, limit: String) -> Self {
        .init("alerts.muted_until", about: [agent, account ?? "", limit])
    }

    /// Of this computer: the folders of a Claude Desktop that keeps its sessions elsewhere.
    public static let desktopFolders = Self("desktop.folders")

    public static let onlineLimits = Self("online.limits")
    public static let onlinePrices = Self("online.prices")
    public static let onlineKeychain = Self("online.keychain")
    /// Claude Desktop's logins, with its key in the keychain, which asks each time.
    public static let onlineDesktop = Self("online.desktop")
    public static let updateAutomatic = Self("update.automatic")
    /// Where other programs can ask (`PacerClient.apiToken` has the rest).
    public static let apiPort = Self("api.port")
    /// What the person calls it. `account` is its id, as `Accounts` has it.
    public static func accountName(_ account: String) -> Self { .init("account.name", about: [account]) }

    /// What the menu bar shows, for every computer of the person's (`MenuBarSetting` reads it).
    public static let menuBar = Self("menubar")
    /// The two switches of Settings → Privacy, for every computer of the person's: `true` or
    /// `false`, and nothing where nobody said.
    public static let telemetryCrashes = Self("telemetry.crashes")
    public static let telemetryUsage = Self("telemetry.usage")

    var path: String {
        // Everything else quoted, also a `/`, which would begin the next part.
        let plain = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~:")
        let parts = about.map { $0.addingPercentEncoding(withAllowedCharacters: plain) ?? "" }
        return (["/v1/settings", word] + parts).joined(separator: "/")
    }
}

/// A setting, as it stands.
public struct Setting: Decodable, Sendable, Equatable {
    public let name: SettingName
    /// For this computer alone, and not for every one.
    public let here: Bool
    /// What holds. Nil where nobody said anything and no rule is the same for everybody.
    public let value: JSON?
    /// When somebody said so. Nil where nobody did.
    public let saidAt: Date?
    /// Why what was said is not what holds, as when a newer Pacer wrote it.
    public let problem: String?
    /// Of the store, in an answer of its own: every later one has at least this.
    public let revision: Int?

    private enum Field: String, CodingKey { case name, about, here, value, saidAt, problem, revision }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        name = SettingName(try fields.decode(String.self, forKey: .name),
                           about: try fields.decodeIfPresent([String].self, forKey: .about) ?? [])
        here = try fields.decode(Bool.self, forKey: .here)
        value = try fields.decodeIfPresent(JSON.self, forKey: .value)
        saidAt = try fields.decodeIfPresent(Date.self, forKey: .saidAt)
        problem = try fields.decodeIfPresent(String.self, forKey: .problem)
        revision = try fields.decodeIfPresent(Int.self, forKey: .revision)
    }
}

/// `/v1/settings`: what was said, and of which there is one also where nothing was.
public struct Settings: Decodable, Sendable, Equatable {
    public let settings: [Setting]
    /// Of the store that they were read from.
    public let revision: Int?

    /// Nil where nothing was said. What holds then, of a limit, has to be asked for:
    /// `PacerClient.setting`.
    public subscript(_ name: SettingName) -> Setting? { settings.first { $0.name == name } }

    /// Those of one kind, as `alert.rule`.
    public func named(_ word: String) -> [Setting] { settings.filter { $0.name.word == word } }
}

/// `/v1/projects`: every project there is, with what people said of it.
public struct Projects: Decodable, Sendable, Equatable {
    /// By id.
    public let projects: [Project]
    /// What to show for the ids of the other lists that are no project of their own.
    public let others: [Other]
    public let pairs: [Pair]
    public let suggestions: [Suggestion]

    public struct Project: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let name: String
        /// The folder on this computer.
        public let path: String?
        public let repository: String?
        /// What was at `path` when Pacer looked last, within a day: `repository`, `plain` or `gone`.
        /// Nil where nobody could look.
        public let state: String?
        /// Other ids that count for it.
        public let also: [String]?
        /// Its colour, if somebody chose one.
        public let hex: String?
        /// What its colour was made of before the import, so that it keeps it.
        public let colorSeed: ColorSeed?
        public let budget: Budget?
    }

    /// A hash of what a project was first known by, which can be an address and is not told.
    public struct ColorSeed: Decodable, Sendable, Equatable {
        public let hash: UInt64

        public init(from decoder: any Decoder) throws {
            let said = try decoder.singleValueContainer()
            // In hexadecimal digits, as a number this large is another one after some readers.
            guard let hash = UInt64(try said.decode(String.self), radix: 16) else {
                throw DecodingError.dataCorruptedError(in: said, debugDescription: "No hash")
            }
            self.hash = hash
        }
    }

    public struct Other: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let name: String
        public let path: String?
        public let repository: String?
    }

    public struct Budget: Decodable, Sendable, Equatable {
        public let on: Bool
        public let dayUSD: Double?
        public let weekUSD: Double?
        public let usedTodayUSD: Double
        /// Today and on the six days before.
        public let usedInWeekUSD: Double
    }

    /// What somebody said of two: with `one`, `project` is part of `other`, else they stay two.
    public struct Pair: Decodable, Sendable, Equatable {
        public let project: String
        public let other: String
        public let one: Bool
        public let saidAt: Date
    }

    /// Two that may be one, which only a person can say.
    public struct Suggestion: Decodable, Sendable, Equatable {
        public let project: String
        public let other: String
        /// A sentence for that person.
        public let why: String
    }
}

/// `/v1/collections`, as they are listed.
public struct Collections: Decodable, Sendable, Equatable {
    public let collections: [Collection]

    public struct Collection: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let name: String
        public let hex: String?
        public let order: Int
        public let projects: [String]
        /// Other collections.
        public let inside: [String]
        public let except: [String]
        /// Of this computer.
        public let folders: [String]
        /// Every project in it, all of the above taken together.
        public let holds: [String]
    }
}
