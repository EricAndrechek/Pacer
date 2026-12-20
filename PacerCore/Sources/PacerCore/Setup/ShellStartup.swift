import Foundation

/// What a person's shell is set up with, as far as Pacer has to know: whether `~/.local/bin` is on
/// its PATH, and whether it has telemetry of its own. Found by reading the files that set it up.
/// Never by starting the shell: that runs whatever is in those files, and macOS then asks, in
/// Pacer's name, for the folders they touch.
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

    /// A variable with which somebody set up Claude Code's telemetry, or turned it off, for what their
    /// shell starts, and the file that has it.
    public struct Telemetry: Equatable, Sendable {
        public let name: String
        /// Below the home folder as `~/…`.
        public let path: String

        public init(name: String, path: String) {
            self.name = name
            self.path = path
        }
    }

    /// The first there is. An app has nothing of it in its environment, so neither has `pacer setup`
    /// that the app starts, and Claude Code's settings go before any shell's: with Pacer's lines in
    /// them, whoever gets this person's telemetry would get nothing more.
    public var telemetry: Telemetry? {
        for file in files {
            for line in readable(file) ?? [] {
                guard let name = Self.telemetryVariable(in: line) else { continue }
                let below = file.path.hasPrefix(home.path + "/")
                return Telemetry(name: name, path: below ? "~" + file.path.dropFirst(home.path.count) : file.path)
            }
        }
        return nil
    }

    /// One that the line gives a value, also for one command only (`alias claude='OTEL_…=… claude'`).
    /// Not one that it reads or takes away, nor one for a container (`docker run -e OTEL_…=…`).
    private static func telemetryVariable(in line: Substring) -> String? {
        guard line.contains("OTEL_") || line.contains(enablesTelemetry) else { return nil }
        let words = line.split { $0.isWhitespace || ";&|({\"'".contains($0) }
        // Fish: `set -gx NAME value`.
        let isFish = words.first == "set" && words.contains {
            $0 == "--export" || ($0.hasPrefix("-") && !$0.hasPrefix("--") && $0.contains("x"))
        }
        for (place, word) in words.enumerated() {
            if word.hasPrefix("#") { return nil }
            let name = word.prefix { $0.isLetter || $0.isNumber || $0 == "_" }
            guard name.hasPrefix("OTEL_") || name == enablesTelemetry else { continue }
            if isFish { return String(name) }
            let isForAContainer = place > 0 && ["-e", "--env"].contains(words[place - 1])
            if line[name.endIndex...].first == "=", !isForAContainer { return String(name) }
        }
        return nil
    }

    private static let enablesTelemetry = "CLAUDE_CODE_ENABLE_TELEMETRY"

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
