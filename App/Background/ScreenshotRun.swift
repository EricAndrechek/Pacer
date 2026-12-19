import AppKit
import PacerCore

/// What the app itself has to know of a run that makes pictures: README pictures
/// (`make screenshots`), and `make render-live`, which uses the same drawing.
@MainActor
enum ScreenshotMode {
    nonisolated static var isActive: Bool { LaunchMode.isActive(.screenshot) }

    /// What the README shows, as its clock. Not the version of the run, which is "dev", nor of the
    /// last release, with which every picture would change after one.
    nonisolated static let pinnedVersion = AppVersionLabel(kind: .release("0.9.4"))

    /// `LayoutShiftProbe` puts each named view's frame here, in points of the window from its top
    /// left, for what is cut from a picture of the window.
    nonisolated static let recordsViewFrames = isActive
    static var viewFrames: [String: CGRect] = [:]

    nonisolated static var outputDirectory: URL {
        let here = URL(filePath: FileManager.default.currentDirectoryPath)
        return folder("PACER_SCREENSHOT_DIR") ?? here.appending(path: "screenshots")
    }

    /// Where `bin/pacer-screenshot-capture.swift` listens, which takes pictures of the window.
    nonisolated static var captureDirectory: URL? { folder("PACER_SCREENSHOT_CAPTURE_DIR") }

    private nonisolated static func folder(_ variable: String) -> URL? {
        guard let path = ProcessInfo.processInfo.environment[variable], !path.isEmpty else { return nil }
        return URL(filePath: path, directoryHint: .isDirectory)
    }

    /// It photographs the app's real window, and does not only draw views.
    nonisolated static var capturesRealWindow: Bool {
        isActive && !LaunchMode.isActive(.liveRender) && captureDirectory != nil
    }

    /// Coloured traffic lights need an app in front. On a CI runner there is nobody to take the
    /// front from, and nowhere else is it ever taken.
    nonisolated static var activatesForCapture: Bool {
        capturesRealWindow && ProcessInfo.processInfo.environment["CI"] == "true"
    }

    /// The one place where a run may show a window on a person's Mac.
    static func isBeneathWallpaper(_ window: NSWindow) -> Bool {
        window.level.rawValue < Int(CGWindowLevelForKey(.desktopWindow))
    }
}
