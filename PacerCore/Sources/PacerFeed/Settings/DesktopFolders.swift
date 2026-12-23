import Foundation
import PacerClient

/// The setting `desktop.folders`: where a Claude Desktop started with its own data folder
/// (`--user-data-dir`) keeps its sessions. Pacer finds the usual one by itself; such a folder is
/// read only once it is named here (`core/docs/settings.md`, "Claude Desktop").
public enum DesktopFolders {
    /// As the setting has them, in their order.
    public static func folders(_ value: JSON?) -> [String] {
        value?["folders"]?.list?.compactMap(\.text) ?? []
    }

    /// What someone typed as a whole path: `~` is their home folder, as in 0.9, where the field
    /// took "~/ClaudeWork". Nil for an empty field or a path that does not start at the top,
    /// which the engine would refuse ("Folders are whole paths").
    public static func path(typed: String) -> String? {
        let typed = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty else { return nil }
        let path = (typed as NSString).expandingTildeInPath
        guard path.hasPrefix("/") else { return nil }
        return path.count > 1 && path.hasSuffix("/") ? String(path.dropLast()) : path
    }

    /// The value with `folders` in place of the ones it had, its other fields kept. Nil where
    /// none is left: the setting is then taken away, and nothing extra is read.
    public static func value(_ folders: [String], keeping value: JSON?) -> JSON? {
        guard !folders.isEmpty else { return nil }
        var fields = value?.object ?? [:]
        fields["folders"] = .texts(folders)
        return .object(fields)
    }

    public static func adding(_ path: String, to value: JSON?) -> JSON? {
        let now = folders(value)
        return Self.value(now.contains(path) ? now : now + [path], keeping: value)
    }

    public static func removing(_ path: String, from value: JSON?) -> JSON? {
        Self.value(folders(value).filter { $0 != path }, keeping: value)
    }
}
