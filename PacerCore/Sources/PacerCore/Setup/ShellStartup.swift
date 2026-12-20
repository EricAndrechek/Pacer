import Foundation

/// Whether a person's shell has `~/.local/bin` on its PATH, found by reading the files that set
/// it up. Never by starting the shell: that runs whatever is in those files, and macOS then asks,
/// in Pacer's name, for the folders they touch.
public struct ShellStartup: Sendable {
    public let home: URL
    public let files: [URL]

    private static let names = [".zshenv", ".zprofile", ".zshrc", ".zlogin", ".profile", ".bash_profile", ".bashrc"]
    /// Past this a file is not read: it is no startup file of a person.
    private static let largest = 1_000_000
    /// Where macOS asks before an app reads. A link may lead there.
    private static let asking = ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage"]

    public init(home: URL, files: [URL]) {
        self.home = home
        self.files = files
    }

    /// `zdotdir` is where zsh looks for its files, when the app's environment has it.
    public init(home: URL = FileManager.default.homeDirectoryForCurrentUser,
                zdotdir: String? = ProcessInfo.processInfo.environment["ZDOTDIR"]) {
        let zsh = zdotdir.flatMap { $0.isEmpty ? nil : URL(filePath: $0) }
        var files = Self.names.map { home.appending(path: $0) }
        if let zsh, zsh.path != home.path {
            files += Self.names.filter { $0.hasPrefix(".z") }.map { zsh.appending(path: $0) }
        }
        files.append(home.appending(path: ".config/fish/config.fish"))
        self.init(home: home, files: files)
    }

    /// One file has a line, not a comment, with the folder in it. If in doubt, no.
    public var looksInLocalBin: Bool {
        files.contains { readable($0)?.contains(where: Self.isPathLine) == true }
    }

    /// The folder itself, or the `env` beside the programs that uv's installer reads in to put it
    /// on the PATH. A line that only starts a program there (`eval "$(~/.local/bin/mise activate)"`)
    /// says nothing of the PATH.
    private static func isPathLine(_ line: Substring) -> Bool {
        let text = line.drop { $0 == " " || $0 == "\t" }
        guard !text.hasPrefix("#") else { return false }
        return text.components(separatedBy: ".local/bin").dropFirst().contains { after in
            let isOfAName = { (c: Character) in c.isLetter || c.isNumber || "._-".contains(c) }
            guard after.hasPrefix("/") else { return !(after.first.map(isOfAName) ?? false) }
            return ["", "env", "env.fish"].contains(String(after.dropFirst().prefix(while: isOfAName)))
        }
    }

    private func readable(_ file: URL) -> [Substring]? {
        let files = FileManager.default
        // Where the file really is decides, also when a folder above it is the link.
        let real = file.resolvingSymlinksInPath()
        let base = home.resolvingSymlinksInPath().path + "/"
        guard !Self.asking.contains(where: { real.path.hasPrefix(base + $0 + "/") || real.path == base + $0 }),
              let keys = try? real.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .volumeIdentifierKey]),
              keys.isRegularFile == true, let size = keys.fileSize, size <= Self.largest,
              let mine = try? home.resolvingSymlinksInPath().resourceValues(forKeys: [.volumeIdentifierKey]),
              let there = keys.volumeIdentifier, let here = mine.volumeIdentifier, there.isEqual(here),
              files.isReadableFile(atPath: real.path),
              let data = try? Data(contentsOf: real), let text = String(data: data, encoding: .utf8)
        else { return nil }
        return text.split(whereSeparator: \.isNewline)
    }
}
