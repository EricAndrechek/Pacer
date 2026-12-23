// The pace card and the Today tile in SwiftUI, with a menu bar item, the native reference for
// the four Rust toolkits on macOS. Charts are Swift Charts, as in Pacer itself.

import AppKit
import Charts
import Observation
import SwiftUI

@Observable
final class Model {
    static let shared = Model()

    var screen: Screen?

    private init() {
        Proto.waitForDaemon(seconds: 10)
        screen = Screen.load()
        watch(since: screen?.revision ?? 0) { screen in
            DispatchQueue.main.async {
                let model = Model.shared
                guard model.screen != screen else { return }
                if model.screen?.trayRows != screen.trayRows {
                    let rows = screen.trayRows.joined(separator: " | ")
                    FileHandle.standardError.write(Data("proto: menu rows \(rows)\n".utf8))
                }
                model.screen = screen
            }
        }
    }
}

final class Delegate: NSObject, NSApplicationDelegate {
    func applicationWillFinishLaunching(_: Notification) {
        // A bare executable, as the Rust ones are run: a Dock icon and a window, like theirs.
        NSApp.setActivationPolicy(.regular)
        NSApp.appearance = NSAppearance(named: Proto.isDark ? .darkAqua : .aqua)
    }

    func applicationDidFinishLaunching(_: Notification) {
        NSApp.activate()
    }

    /// Closing the window leaves the menu bar item.
    func applicationShouldTerminateAfterLastWindowClosed(_: NSApplication) -> Bool { false }
}

@main
struct PacerSwiftUI: App {
    @NSApplicationDelegateAdaptor(Delegate.self) var delegate

    init() {
        Proto.markMain()
        _ = Model.shared
    }

    var body: some Scene {
        Window("Pacer", id: "main") {
            Page(model: Model.shared)
        }
        .windowResizability(.contentSize)

        MenuBarExtra {
            TrayMenu(model: Model.shared)
        } label: {
            Text("Pacer")
        }
    }
}

struct TrayMenu: View {
    let model: Model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        ForEach(model.screen?.trayRows ?? [], id: \.self) { row in
            Text(row)
        }
        Divider()
        Button("Open") {
            openWindow(id: "main")
            NSApp.activate()
        }
        Button("Quit") { NSApp.terminate(nil) }
    }
}

struct Palette {
    var background, card, border, text, secondary, grid, even, chip: Color

    init(dark: Bool) {
        if dark {
            (background, card, border, text) = (.hex(0x1c1c1e), .hex(0x2c2c2e), .hex(0x3a3a3c), .hex(0xf2f2f7))
            (secondary, grid, even, chip) = (.hex(0x98989f), .hex(0x3a3a3c), .hex(0x8e8e93), .hex(0x3a3a3c))
        } else {
            (background, card, border, text) = (.hex(0xf2f2f7), .hex(0xffffff), .hex(0xd8d8dc), .hex(0x1c1c1e))
            (secondary, grid, even, chip) = (.hex(0x6c6c70), .hex(0xe5e5ea), .hex(0x8e8e93), .hex(0xe9e9ee))
        }
    }

    func band(_ band: Band) -> Color {
        switch band {
        case .green: .hex(0x30a44f)
        case .yellow: .hex(0xd4a500)
        case .orange: .hex(0xf07d1a)
        case .red: .hex(0xe03a30)
        }
    }
}

extension Color {
    static func hex(_ rgb: UInt32) -> Color {
        Color(
            red: Double(rgb >> 16 & 0xff) / 255,
            green: Double(rgb >> 8 & 0xff) / 255,
            blue: Double(rgb & 0xff) / 255
        )
    }
}

struct Page: View {
    let model: Model
    private let p = Palette(dark: Proto.isDark)

    var body: some View {
        let screen = model.screen
        ZStack(alignment: .topLeading) {
            p.background
            if let screen {
                VStack(alignment: .leading, spacing: 16) {
                    Card(p: p) {
                        VStack(alignment: .leading, spacing: 10) {
                            Text("Rate-limit pace").font(.system(size: 15)).foregroundStyle(p.text)
                            Text(screen.account).font(.system(size: 12)).foregroundStyle(p.secondary)
                            HStack(alignment: .top, spacing: 16) {
                                ForEach(screen.limits) { LimitColumn(limit: $0, p: p) }
                            }
                        }
                    }
                    Card(p: p) {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("Today").font(.system(size: 15)).foregroundStyle(p.text)
                            Text(screen.today).font(.system(size: 34)).foregroundStyle(p.text)
                            Text("spent so far").font(.system(size: 12)).foregroundStyle(p.secondary)
                        }
                    }
                    .frame(width: 220)
                }
                .padding(20)
                FrameMark().frame(width: 0, height: 0)
            } else {
                Text("Waiting for the engine…").foregroundStyle(p.secondary).padding(20)
            }
        }
        .frame(width: 900, height: 560)
    }
}

struct Card<Content: View>: View {
    let p: Palette
    @ViewBuilder var content: Content

    var body: some View {
        content
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
            .overlay(RoundedRectangle(cornerRadius: 10).stroke(p.border, lineWidth: 1))
    }
}

struct LimitColumn: View {
    let limit: Limit
    let p: Palette

    var body: some View {
        let band = p.band(limit.band)
        VStack(alignment: .leading, spacing: 8) {
            Text(limit.label).font(.system(size: 13)).foregroundStyle(p.secondary)
            Text(limit.big).font(.system(size: 26)).foregroundStyle(band)
            Text(limit.chip)
                .font(.system(size: 11))
                .foregroundStyle(p.text)
                .padding(.horizontal, 8)
                .padding(.vertical, 2)
                .background(Capsule().fill(p.chip))
            Chart {
                ForEach([0.0, 25, 50, 75, 100], id: \.self) { y in
                    RuleMark(y: .value("percent", y)).foregroundStyle(p.grid).lineStyle(StrokeStyle(lineWidth: 1))
                }
                ForEach([0.0, 1.0], id: \.self) { x in
                    LineMark(x: .value("share", x), y: .value("percent", x * 100), series: .value("line", "even"))
                        .foregroundStyle(p.even)
                        .lineStyle(StrokeStyle(lineWidth: 1.5, dash: [5, 4]))
                }
                ForEach(Array(limit.line.enumerated()), id: \.offset) { _, point in
                    LineMark(x: .value("share", point.x), y: .value("percent", point.y), series: .value("line", "used"))
                        .foregroundStyle(band)
                        .lineStyle(StrokeStyle(lineWidth: 2))
                }
            }
            .chartXScale(domain: 0...1)
            .chartYScale(domain: 0...100)
            .chartXAxis(.hidden)
            .chartYAxis(.hidden)
            .chartLegend(.hidden)
            .frame(height: 180)
            Text(limit.resetsIn).font(.system(size: 11)).foregroundStyle(p.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Times the first frame with data: the second display-link tick after the page is in a window,
/// so the frame before it was on screen, as the web view's two `requestAnimationFrame`s are.
struct FrameMark: NSViewRepresentable {
    func makeNSView(context _: Context) -> MarkView { MarkView() }
    func updateNSView(_: MarkView, context _: Context) {}

    final class MarkView: NSView {
        private var link: CADisplayLink?
        private var ticks = 0

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil, link == nil, !Proto.firstFrameMarked else { return }
            let link = displayLink(target: self, selector: #selector(tick))
            link.add(to: .main, forMode: .common)
            self.link = link
        }

        @objc private func tick(_ link: CADisplayLink) {
            ticks += 1
            guard ticks >= 2 else { return }
            Proto.markFirstFrame()
            link.invalidate()
            self.link = nil
        }
    }
}
