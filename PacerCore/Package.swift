// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "PacerCore",
    platforms: [.macOS(.v15)],
    products: [
        .library(name: "PacerCore", targets: ["PacerCore"]),
        .library(name: "PacerUI", targets: ["PacerUI"]),
        .library(name: "PacerClient", targets: ["PacerClient"]),
        .library(name: "PacerPace", targets: ["PacerPace"]),
        .library(name: "PacerRelaunch", targets: ["PacerRelaunch"]),
        // Test support only: the throwaway packages in bin/ that reuse PacerCore's test files link it.
        .library(name: "PacerTestSandbox", targets: ["PacerTestSandbox"]),
    ],
    targets: [
        .target(
            name: "PacerCore",
            dependencies: ["PacerRelaunch"],
            resources: [
                .copy("Resources/litellm-pricing.json"),
                .copy("Resources/price-history.json"),
            ]
        ),
        // Asks the daemon (`core/`, `pacerd`) over its socket. Knows no view and nothing of
        // PacerCore, so that what it can do is what the API can do.
        .target(name: "PacerClient"),
        // Shared SwiftUI views + design primitives. Depends on
        // PacerCore for `PaceBand`, `UsageBand`, etc. so the chart
        // and gauge use the same band classification the app and
        // widget agree on. Imported by the App target and the
        // PacerWidgets extension target — keeps one source of truth
        // for any visual the user sees in more than one place.
        .target(
            name: "PacerUI",
            dependencies: ["PacerCore"]
        ),
        // The `pacer` command line's pacing commands (#194): the Swift port of
        // what was `Skills/pacer/pace.sh` (replaced by `pacer`), kept as a
        // library so `swift test` covers it and the CLI target is a thin `main`.
        .target(
            name: "PacerPace",
            dependencies: ["PacerCore"]
        ),
        // Relaunching Pacer after it exits without quitting (#412): the policy,
        // the wire format, and the relauncher that `Relauncher/main.swift`
        // runs. No dependencies, not even Foundation, so the relauncher that
        // links it stays tiny; PacerCore and the app use it from their side.
        .target(name: "PacerRelaunch"),
        // Every test process gets a private temp root that is removed at exit
        // (and swept after a crash), so no run leaves files on the machine.
        // Test targets must depend on `PacerTestSandbox`; `TestSandboxTests`
        // in each proves the root is active.
        .target(name: "PacerTestSandboxC", path: "Sources/PacerTestSandboxC"),
        .target(name: "PacerTestSandbox", dependencies: ["PacerTestSandboxC"]),
        .testTarget(
            name: "PacerCoreTests",
            dependencies: ["PacerCore", "PacerUI", "PacerRelaunch", "PacerTestSandbox"],
            // The forecast arena's port fixtures (`research/arena`,
            // `arena port-fixtures`): synthetic inputs and the Python
            // reference's outputs, which the Swift ports must reproduce.
            // `HangFixtures`: real main-thread stacks of "App Hanging" events
            // (`HangFingerprintTests`). `PriceSyncFixtures`: catalog payloads
            // that both `bin/price-catalog-sync.py` and the app merge
            // (`PricingCatalogParityTests`, which read them by path; the
            // script's own tests read them too).
            exclude: ["PriceSyncFixtures"],
            resources: [.copy("ArenaFixtures"), .copy("HangFixtures")]
        ),
        // Against the answers that the Rust tests check too, read by path from `core/`.
        .testTarget(
            name: "PacerClientTests",
            dependencies: ["PacerClient", "PacerTestSandbox"]
        ),
        .testTarget(
            name: "PacerPaceTests",
            dependencies: ["PacerPace", "PacerCore", "PacerTestSandbox"],
            // The frozen bash implementation the port is compared against.
            exclude: ["Oracle"]
        ),
        .testTarget(
            name: "PacerRelaunchTests",
            dependencies: ["PacerRelaunch", "PacerTestSandbox"]
        ),
    ]
)
