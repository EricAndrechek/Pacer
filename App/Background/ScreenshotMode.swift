import AppKit
import PacerCore

/// What the app itself has to know of a run that makes pictures: those of the README
/// (`ReadmePictures`), and `make render-live`, which uses the same drawing.
@MainActor
enum ScreenshotMode {
    nonisolated static var isActive: Bool { LaunchMode.isActive(.screenshot) }

    /// What the README shows, as its clock. Not the version of the run, which is "dev", nor of the
    /// last release, with which every picture would change after one.
    nonisolated static let pinnedVersion = AppVersionLabel(kind: .release("1.0.0"))

    /// `LayoutShiftProbe` puts each named view's frame here, in points of the window from its top
    /// left, for what is cut from a picture of the window.
    nonisolated static let recordsViewFrames = isActive
    static var viewFrames: [String: CGRect] = [:]

    nonisolated static var outputDirectory: URL {
        let here = URL(filePath: FileManager.default.currentDirectoryPath)
        return folder("PACER_SCREENSHOT_DIR") ?? here.appending(path: "screenshots")
    }

    /// Where `bin/pacer-screenshot-capture.swift` listens, which photographs the real window.
    nonisolated static var captureDirectory: URL? { folder("PACER_SCREENSHOT_CAPTURE_DIR") }

    private nonisolated static func folder(_ variable: String) -> URL? {
        guard let path = ProcessInfo.processInfo.environment[variable], !path.isEmpty else { return nil }
        return URL(filePath: path, directoryHint: .isDirectory)
    }

    /// It shows the app's real window, in front, as only a window in front has coloured traffic
    /// lights. Only on a runner of GitHub's, where there is nobody to take the front from.
    nonisolated static var showsWindow: Bool {
        isActive && !LaunchMode.isActive(.liveRender) && captureDirectory != nil
            && ProcessInfo.processInfo.environment["CI"] == "true"
    }
}
