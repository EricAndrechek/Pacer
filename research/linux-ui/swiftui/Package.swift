// swift-tools-version: 6.0
// The same screen in SwiftUI, as the native reference for the macOS runs. Built with
// `swift build -c release`; it asks the engine the same way the Rust ones do (one GET per
// connection to the daemon's socket, `/v1/changes` for when to ask again).
import PackageDescription

let package = Package(
    name: "pacer-swiftui",
    platforms: [.macOS(.v14)],
    targets: [
        .executableTarget(
            name: "pacer-swiftui",
            path: "Sources",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
    ]
)
