import Foundation

/// Puts `pacer` where a terminal finds it, for an app that did not come from Homebrew, whose
/// cask links it itself (#257). What that one links to is the path that 0.9 had the program at, and
/// which every app still has (bin/old-command-path.sh).
///
/// `/usr/local/bin` is the one folder on macOS's own PATH that a link can go in. Often it is the
/// person's already (Homebrew on Intel, many tools), and no password is needed. On a fresh Apple
/// Silicon Mac it is root's, or not there, and macOS would ask for one, with words that on macOS 27
/// say it cannot tell the script is free of malware. So the places go in this order, and the first
/// that works is the one:
///
/// 1. `/usr/local/bin`, where the person can write.
/// 2. `~/.local/bin`, where it is there and their shell looks in it (`ShellStartup`).
/// 3. `/usr/local/bin`, with the password, once.
///
/// Either way it links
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
    /// The second place, in the person's own folder.
    public let local: URL
    private let shell: ShellStartup
    /// Where Homebrew's cask puts its link, on Apple Silicon and on Intel.
    private let homebrew: [URL]

    public static let usualPath = "/usr/local/bin/pacer"
    /// What a link to Pacer's program ends with, the second one that of 0.9.
    private static let programs = ["/Contents/MacOS/pacerd", "/Contents/Helpers/PacerCLI.app/Contents/MacOS/pacer"]

    public init(program: URL, own: URL, shared: URL = URL(filePath: usualPath),
                local: URL = FileManager.default.homeDirectoryForCurrentUser.appending(path: ".local/bin/pacer"),
                shell: ShellStartup = ShellStartup(),
                homebrew: [URL] = ["/opt/homebrew/bin/pacer", usualPath].map { URL(filePath: $0) }) {
        self.program = program
        self.own = own
        self.shared = shared
        self.local = local
        self.shell = shell
        self.homebrew = homebrew
    }

    /// Of the app that runs.
    public static func ofTheApp(_ app: URL = Bundle.main.bundleURL) -> CommandLink {
        CommandLink(program: app.appending(path: BackgroundAgent.programPath),
                    own: ProgramLink.ofTheApp(app).link)
    }

    private func isOurs(_ place: URL) -> Bool {
        Self.target(of: place) == own.path
    }

    /// Where the link is, or would go. One that is there stays where it is; and one of another
    /// program in the first place is not jumped over, as two different `pacer` on one PATH would be
    /// worse than none.
    public var place: URL {
        if isOurs(shared) { return shared }
        if isOurs(local) { return local }
        let files = FileManager.default
        if Self.target(of: shared) != nil || files.fileExists(atPath: shared.path) { return shared }
        if !Self.needsPassword(shared) { return shared }
        return localFits ? local : shared
    }

    /// The folder as the person says it, for the words around the switch.
    public var folderWords: String {
        (place.deletingLastPathComponent().path as NSString).abbreviatingWithTildeInPath
    }

    /// Its folder is there and can be written, and the shell looks in it.
    private var localFits: Bool {
        let folder = local.deletingLastPathComponent()
        var isFolder: ObjCBool = false
        return FileManager.default.fileExists(atPath: folder.path, isDirectory: &isFolder) && isFolder.boolValue
            && FileManager.default.isWritableFile(atPath: folder.path) && shell.looksInLocalBin
    }

    public func state() -> State {
        let files = FileManager.default
        let here = place
        if let target = try? files.destinationOfSymbolicLink(atPath: here.path) {
            if target == own.path { return .on }
            return isPacer(here) ? .homebrew(path: here.path) : .taken(path: here.path)
        }
        if files.fileExists(atPath: here.path) { return .taken(path: here.path) }
        let cask = homebrew.first { $0 != here && isPacer($0) }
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
    public var needsPassword: Bool { Self.needsPassword(place) }

    private static func needsPassword(_ place: URL) -> Bool {
        // The nearest folder that is there decides, as the others are made in it.
        let files = FileManager.default
        var folder = place.deletingLastPathComponent()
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
        let here = place
        let folder = here.deletingLastPathComponent()
        if Self.needsPassword(here) {
            // Not `ln -sf`: what came there since the look is not ours to replace.
            try asRoot("/bin/mkdir -p \(quoted(folder)) && /bin/ln -s \(quoted(own)) \(quoted(here))")
        } else {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.createSymbolicLink(at: here, withDestinationURL: own)
        }
    }

    /// The person's own link stays: agents start Pacer by it, whether or not a terminal finds it.
    public func remove(asRoot: (String) throws -> Void) throws {
        guard state() == .on else { return }
        let here = place
        if Self.needsPassword(here) {
            try asRoot("[ \"$(/usr/bin/readlink \(quoted(here)))\" = \(quoted(own)) ] && /bin/rm -f \(quoted(here))")
        } else {
            try FileManager.default.removeItem(at: here)
        }
    }

    /// For the shell, whatever is in the path.
    private func quoted(_ file: URL) -> String {
        "'" + file.path.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }
}
