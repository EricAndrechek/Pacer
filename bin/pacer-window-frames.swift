// Read-only: where a process's windows are, in the Cocoa coordinates Pacer
// stores (origin at the bottom-left of the primary display, y up), from the
// window server's list. Touches no window, takes no input, captures no pixels
// (window bounds need no Screen Recording permission).
//
//   swiftc -O bin/pacer-window-frames.swift -o build/pacer-window-frames
//   build/pacer-window-frames <pid>                  # "x y w h" per on-screen normal-level window
//   build/pacer-window-frames --on-display x y w h   # exit 0 if half of the frame is on one display
//
// Used by bin/dev-reshow-placement-check.sh (#586).
import CoreGraphics
import Foundation

let args = Array(CommandLine.arguments.dropFirst())

// Quartz global coordinates start at the primary display's top-left with y
// down; Cocoa's (NSWindow.frame, PacerMainWindowFrame) at its bottom-left
// with y up.
let primaryHeight = CGDisplayBounds(CGMainDisplayID()).height
func cocoa(_ quartz: CGRect) -> CGRect {
    CGRect(x: quartz.minX, y: primaryHeight - quartz.maxY, width: quartz.width, height: quartz.height)
}
func text(_ value: CGFloat) -> String {
    value.isFinite ? String(Int(value.rounded())) : "nan"
}

if args.first == "--on-display" {
    let values = args.dropFirst().compactMap { Double($0) }
    guard values.count == 4 else {
        FileHandle.standardError.write(Data("usage: pacer-window-frames --on-display x y w h\n".utf8))
        exit(64)
    }
    let frame = CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
    var count: UInt32 = 0
    CGGetActiveDisplayList(0, nil, &count)
    var displays = [CGDirectDisplayID](repeating: 0, count: Int(count))
    CGGetActiveDisplayList(count, &displays, &count)
    let onOne = displays.prefix(Int(count)).contains { display in
        let overlap = cocoa(CGDisplayBounds(display)).intersection(frame)
        return !overlap.isNull && overlap.width * overlap.height >= frame.width * frame.height / 2
    }
    exit(onOne ? 0 : 1)
}

guard args.count == 1, let pid = pid_t(args[0]) else {
    FileHandle.standardError.write(Data("usage: pacer-window-frames <pid> | --on-display x y w h\n".utf8))
    exit(64)
}
let windows = CGWindowListCopyWindowInfo(
    [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
for entry in windows {
    guard (entry[kCGWindowOwnerPID as String] as? pid_t) == pid,
          (entry[kCGWindowLayer as String] as? Int) == 0,
          let bounds = entry[kCGWindowBounds as String] as? [String: Any],
          let quartz = CGRect(dictionaryRepresentation: bounds as CFDictionary)
    else { continue }
    let frame = cocoa(quartz)
    print("\(text(frame.minX)) \(text(frame.minY)) \(text(frame.width)) \(text(frame.height))")
}
