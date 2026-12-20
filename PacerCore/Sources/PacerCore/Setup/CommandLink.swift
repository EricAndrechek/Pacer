import Foundation

/// Puts `pacer` where a terminal finds it, for an app that did not come from Homebrew, whose
/// cask links it itself (#257). What that one links to is the path that 0.9 had the program at, and
/// which every app still has (bin/old-command-path.sh).
///
/// `/usr/local/bin` is the one folder on macOS's own PATH that a link can go in. Often it is the
/// person's already (Homebrew on Intel, many tools), and no password is needed. On a fresh Apple
/// Silicon Mac it is root's, or not there, and macOS asks for one, once. Either way it links
///
///     /usr/local/bin/pacer → ~/Library/Application Support/Pacer/bin/pacer → pacerd in the app
///
/// The one in the middle is the person's own file, and is pointed at the app at each launch
/// (`ProgramLink`). So an app that was moved or updated never needs the password again.
///
/// Never replaces a `pacer` that is not ours, and takes away only its own.
public struct CommandLink: Sendable {
    public enum State: Equatable, Sendable {
        case off
        case on
        /// Homebrew put it there.
        case homebrew(path: String)
        /// Another `pacer` is where ours would go.
        case taken(path: String)
    }

    /// The program in the app.
    public let program: URL
    public let own: URL
    public let shared: URL
    /// Where Homebrew's cask puts its link, on Apple Silicon and on Intel.
    private let homebrew: [URL]

    public static let usualPath = "/usr/local/bin/pacer"
    /// What a link to Pacer's program ends with, the second one that of 0.9.
    private static let programs = ["/Contents/MacOS/pacerd", "/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer"]

    public init(program: URL, own: URL, shared: URL = URL(filePath: usualPath),
                homebrew: [URL] = ["/opt/homebrew/bin/pacer", usualPath].map { URL(filePath: $0) }) {
        self.program = program
        self.own = own
        self.shared = shared
        self.homebrew = homebrew
    }

    /// Of the app that runs.
    public static func ofTheApp(_ app: URL = Bundle.main.bundleURL) -> CommandLink {
        CommandLink(program: app.appending(path: BackgroundAgent.programPath),
                    own: ProgramLink.ofTheApp(app).link)
    }

    public func state() -> State {
        let files = FileManager.default
        if let target = try? files.destinationOfSymbolicLink(atPath: shared.path) {
            if target == own.path { return .on }
            return isPacer(shared) ? .homebrew(path: shared.path) : .taken(path: shared.path)
        }
        if files.fileExists(atPath: shared.path) { return .taken(path: shared.path) }
        let cask = homebrew.first { $0 != shared && isPacer($0) }
        return cask.map { .homebrew(path: $0.path) } ?? .off
    }

    /// Also one that leads nowhere any more, as its app was moved or thrown away.
    private func isPacer(_ link: URL) -> Bool {
        guard let target = Self.target(of: link) else { return false }
        return Self.programs.contains { link.resolvingSymlinksInPath().path.hasSuffix($0) || target.hasSuffix($0) }
    }

    private static func target(of link: URL) -> String? {
        try? FileManager.default.destinationOfSymbolicLink(atPath: link.path)
    }

    /// Points a link of Homebrew's that leads nowhere at this app, as Homebrew does that only at its
    /// own updates, and this app makes its updates itself. One that leads to an app stays as it is.
    /// Whether there was one.
    @discardableResult
    public func mendHomebrews() throws -> Bool {
        let app = program.path.dropLast(Self.programs[0].count)
        var mended = false
        for link in homebrew where !FileManager.default.fileExists(atPath: link.path) {
            guard let target = Self.target(of: link),
                  let place = Self.programs.first(where: { target.hasSuffix("Pacer.app" + $0) }) else { continue }
            mended = try ProgramLink(program: URL(filePath: app + place), link: link).keep() || mended
        }
        return mended
    }

    /// Whether macOS will ask for an administrator's password.
    public var needsPassword: Bool {
        // The nearest folder that is there decides, as the others are made in it.
        let files = FileManager.default
        var folder = shared.deletingLastPathComponent()
        while folder.path != "/" {
            var isFolder: ObjCBool = false
            if files.fileExists(atPath: folder.path, isDirectory: &isFolder) {
                return !(isFolder.boolValue && files.isWritableFile(atPath: folder.path))
            }
            folder.deleteLastPathComponent()
        }
        return true
    }

    /// `asRoot` runs a line of shell with an administrator's password, where one is needed.
    public func add(asRoot: (String) throws -> Void) throws {
        guard state() == .off else { return }
        try ProgramLink(program: program, link: own).keep()
        let folder = shared.deletingLastPathComponent()
        if needsPassword {
            // Not `ln -sf`: what came there since the look is not ours to replace.
            try asRoot("/bin/mkdir -p \(quoted(folder)) && /bin/ln -s \(quoted(own)) \(quoted(shared))")
        } else {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.createSymbolicLink(at: shared, withDestinationURL: own)
        }
    }

    /// The person's own link stays: agents start Pacer by it, whether or not a terminal finds it.
    public func remove(asRoot: (String) throws -> Void) throws {
        guard state() == .on else { return }
        if needsPassword {
            try asRoot("[ \"$(/usr/bin/readlink \(quoted(shared)))\" = \(quoted(own)) ] && /bin/rm -f \(quoted(shared))")
        } else {
            try FileManager.default.removeItem(at: shared)
        }
    }

    /// For the shell, whatever is in the path.
    private func quoted(_ file: URL) -> String {
        "'" + file.path.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
