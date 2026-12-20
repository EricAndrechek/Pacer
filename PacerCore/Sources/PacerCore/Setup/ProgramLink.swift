import Foundation

/// `~/Library/Application Support/Pacer/bin/pacer`, which leads to the program in the app wherever
/// the app is. What starts `pacer` in a Claude Code session looks here first: the plugin for agents,
/// and the script in its skill. So it is there whether or not somebody has `pacer` in a terminal,
/// whose link in `/usr/local/bin` leads to it.
public struct ProgramLink: Sendable {
    let program: URL
    let link: URL

    public init(program: URL, link: URL) {
        self.program = program
        self.link = link
    }

    public static func ofTheApp(_ app: URL = Bundle.main.bundleURL) -> ProgramLink {
        ProgramLink(program: app.appending(path: BackgroundAgent.programPath),
                    link: URL.applicationSupportDirectory.appending(path: "Pacer/bin/pacer"))
    }

    /// Whether it had to be changed.
    @discardableResult
    public func keep() throws -> Bool {
        let files = FileManager.default
        // macOS runs an app that was never moved out of its download from a folder that is gone
        // when it quits.
        guard files.isExecutableFile(atPath: program.path), !program.path.contains("/AppTranslocation/") else {
            return false
        }
        let target = try? files.destinationOfSymbolicLink(atPath: link.path)
        if target == program.path { return false }
        // A file there is somebody's own.
        if target == nil, files.fileExists(atPath: link.path) { return false }
        let folder = link.deletingLastPathComponent()
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        // In one step: agents start it many times an hour, and one that finds nothing goes on
        // without a limit.
        let new = folder.appending(path: ".pacer-\(UUID().uuidString)")
        try files.createSymbolicLink(at: new, withDestinationURL: program)
        guard rename(new.path, link.path) == 0 else {
            let code = POSIXErrorCode(rawValue: errno) ?? .EIO
            try? files.removeItem(at: new)
            throw POSIXError(code)
        }
        return true
    }
}
