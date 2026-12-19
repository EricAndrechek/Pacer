// swift-tools-version: 6.0
import PackageDescription

// What the app is made of, less its windows. Nothing here counts, stores or judges: the daemon
// (`core/`, `pacerd`) does, and `PacerClient` asks it.
let package = Package(
    name: "PacerCore",
    platforms: [.macOS(.v15)],
    products: [
        .library(name: "PacerCore", targets: ["PacerCore"]),
        .library(name: "PacerClient", targets: ["PacerClient"]),
        .library(name: "PacerUI", targets: ["PacerUI"]),
        .library(name: "PacerFeed", targets: ["PacerFeed"]),
    ],
    targets: [
        // This Mac: preferences, updates, what is sent, the login item, the clock, and what is
        // decided about numbers for people to see (bands, names, columns).
        .target(name: "PacerCore"),
        // Asks the daemon over its socket. Knows no view and nothing of PacerCore, so that what
        // it can do is what the API can do.
        .target(name: "PacerClient"),
        // The views that the app and its widgets share. They take plain values.
        .target(name: "PacerUI", dependencies: ["PacerCore"]),
        // How a view of the app gets an answer and hears that it changed: `CoreFeed` and
        // `.reading`. Not in PacerUI, as a widget asks nothing.
        .target(name: "PacerFeed", dependencies: ["PacerClient", "PacerCore", "PacerUI"]),
        // Every test process gets a private temp root that is removed at exit (and swept after a
        // crash), so no run leaves files on the machine. Test targets must depend on
        // `PacerTestSandbox`; `TestSandboxTests` in each proves the root is active.
        .target(name: "PacerTestSandboxC", path: "Sources/PacerTestSandboxC"),
        .target(name: "PacerTestSandbox", dependencies: ["PacerTestSandboxC"]),
        .testTarget(
            name: "PacerCoreTests",
            dependencies: ["PacerCore", "PacerUI", "PacerTestSandbox"],
            // Real main-thread stacks of "App Hanging" events (`HangFingerprintTests`).
            resources: [.copy("HangFixtures")]
        ),
        // Against the answers that the Rust tests check too, read by path from `core/`.
        .testTarget(name: "PacerClientTests", dependencies: ["PacerClient", "PacerTestSandbox"]),
        .testTarget(
            name: "PacerFeedTests", dependencies: ["PacerFeed", "PacerClient", "PacerTestSandbox"]
        ),
    ]
)
