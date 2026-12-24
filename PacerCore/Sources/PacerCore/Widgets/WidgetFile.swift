import Foundation

/// All that the widgets draw, as the daemon writes it down for them: `core/docs/widget-file.md`.
///
/// macOS starts a program for a moment to draw a widget, and that one opens nothing of Pacer's
/// but this file. There are only days and moments in it: what "today" and "idle" are is worked
/// out for the moment that a widget is drawn for (`WidgetUsage`, `WidgetLimits`).
public struct WidgetFile: Decodable, Equatable, Sendable {
    public struct Account: Decodable, Equatable, Sendable {
        var id: String
        var windows: [Window]
        var session: Session?
        var days: [Day]
    }

    public struct Window: Decodable, Equatable, Sendable {
        var identity: String
        var label: String
        var group: String
        var scoped: Bool?
        var isActive: Bool?
        var lengthSeconds: Double
        var usedPercent: Double
        var resetsAt: Date?
        var points: [Point]
        /// The daemon's estimate between two readings, as in `/v1/limits`; nil where there is none.
        /// The file is not written again only because one stopped: past `liveUntil` the reading holds.
        var livePercentage: Double?
        var liveIsEstimate: Bool?
        var liveUntil: Date?

        var live: LiveEstimate? {
            LiveEstimate(percent: livePercentage, isEstimate: liveIsEstimate, until: liveUntil)
        }

        /// What people read. A limit of one model can have the model's id for a label.
        var name: String { scoped ?? false ? pacerModelDisplayName(label) : label }
    }

    public struct Point: Decodable, Equatable, Sendable {
        public var at: Date
        public var usedPercent: Double
        var afterGap: Bool?

        /// Nobody read it for a while before this, so no line leads here.
        public var isAfterGap: Bool { afterGap ?? false }
    }

    public struct Session: Decodable, Equatable, Sendable {
        public var project: String?
        public var model: String?
        public var costUSD: Double
        public var totalTokens: Int64
        public var firstActiveAt: Date
        public var lastActiveAt: Date
    }

    struct Day: Decodable, Equatable, Sendable {
        var date: String
        var costUSD: Double
        var totalTokens: Int64
        var models: [String: Double]
        var projects: [String: Double]
    }

    public struct Project: Decodable, Equatable, Identifiable, Sendable {
        public var id: String
        public var name: String
    }

    /// The one form that this reads. A new field does not change it.
    static let version = 1
    /// Who used something that no account is known for.
    static let unattributed = "unattributed"

    var version: Int
    var activeAccountId: String?
    var accounts: [Account]
    var projects: [Project]
}

extension WidgetFile {
    /// Nil for what is as good as no file: nothing in it, as after a power cut, or a form that a
    /// later version of the daemon writes.
    public init?(_ text: Data) {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let file = try? decoder.decode(Self.self, from: text), file.version == Self.version else { return nil }
        self = file
    }

    /// With nothing in it, as the daemon's first one is: no widget has to be drawn for that.
    public var isEmpty: Bool { accounts.isEmpty && projects.isEmpty }

    /// The daemon's, as it is now. A new one takes the place of the old one in one step, so it is
    /// always whole.
    public static func read() -> WidgetFile? {
        place.flatMap { try? Data(contentsOf: $0) }.flatMap(Self.init)
    }

    /// In the folder that the app and its widgets share. `PACER_WIDGET_FILE` is for a render.
    public static var place: URL? {
        if let other = ProcessInfo.processInfo.environment["PACER_WIDGET_FILE"] { return URL(filePath: other) }
        // macOS would ask the person at the Mac about a program that has no right to the folder.
        guard !PacerPreferences.isTestProcess else { return nil }
        return AppGroup.folder?.appending(path: "widgets.json")
    }
}
