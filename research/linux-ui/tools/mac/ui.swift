// What a person would do with the window and the menu bar item, on a disposable macOS box with
// nobody at it: never anywhere else. Through Accessibility, as the box's ssh session is allowed
// to; a click is posted only where a menu bar item does not answer AXPress.
//
//   ui find PID          the program's window id, for `screencapture -l`
//   ui close PID         its window's close button
//   ui menu PID          opens its menu bar item and prints the menu's rows
//   ui click PID LABEL   opens it and picks the row LABEL

import AppKit
import ApplicationServices

let arguments = CommandLine.arguments
guard arguments.count >= 3, let pid = pid_t(arguments[2]) else {
    FileHandle.standardError.write(Data("usage: ui find|close|menu|click PID [LABEL]\n".utf8))
    exit(2)
}
let app = AXUIElementCreateApplication(pid)
AXUIElementSetMessagingTimeout(app, 2)

func attribute(_ element: AXUIElement, _ name: String) -> AnyObject? {
    var value: AnyObject?
    return AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success ? value : nil
}

func children(_ element: AXUIElement) -> [AXUIElement] {
    attribute(element, kAXChildrenAttribute) as? [AXUIElement] ?? []
}

func title(_ element: AXUIElement) -> String {
    for name in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute] {
        if let text = attribute(element, name) as? String, !text.isEmpty { return text }
    }
    return ""
}

func windowID() -> Int? {
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    let mine = all.filter { ($0[kCGWindowOwnerPID as String] as? Int32) == pid && ($0[kCGWindowLayer as String] as? Int) == 0 }
    let area = { (window: [String: Any]) -> Double in
        let bounds = window[kCGWindowBounds as String] as? [String: Double] ?? [:]
        return (bounds["Width"] ?? 0) * (bounds["Height"] ?? 0)
    }
    return mine.max { area($0) < area($1) }?[kCGWindowNumber as String] as? Int
}

/// The program's own menu bar items, right of the clock's side of the menu bar.
func statusItems() -> [AXUIElement] {
    guard let bar = attribute(app, "AXExtrasMenuBar") else { return [] }
    return children(bar as! AXUIElement)
}

func openMenu() -> AXUIElement? {
    guard let item = statusItems().first else {
        print("no menu bar item")
        return nil
    }
    func menu() -> AXUIElement? { children(item).first { attribute($0, kAXRoleAttribute) as? String == kAXMenuRole } }
    // A press opens the menu, and the program answers only once it closes: do not wait for it.
    AXUIElementSetMessagingTimeout(item, 0.3)
    _ = AXUIElementPerformAction(item, kAXPressAction as CFString)
    AXUIElementSetMessagingTimeout(item, 2)
    for _ in 0..<20 {
        if let open = menu() { return open }
        usleep(50000)
    }
    // A menu bar item that is a view of its own: a click at its middle.
    guard let place = attribute(item, kAXPositionAttribute), let size = attribute(item, kAXSizeAttribute) else { return nil }
    var origin = CGPoint.zero
    var extent = CGSize.zero
    AXValueGetValue(place as! AXValue, .cgPoint, &origin)
    AXValueGetValue(size as! AXValue, .cgSize, &extent)
    let middle = CGPoint(x: origin.x + extent.width / 2, y: origin.y + extent.height / 2)
    for type in [CGEventType.leftMouseDown, .leftMouseUp] {
        CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: middle, mouseButton: .left)?.post(tap: .cghidEventTap)
        usleep(30000)
    }
    print("(opened with a click)")
    for _ in 0..<40 {
        if let open = menu() { return open }
        usleep(50000)
    }
    return nil
}

switch arguments[1] {
case "find":
    guard let id = windowID() else { exit(1) }
    print(id)
case "close":
    let windows = attribute(app, kAXWindowsAttribute) as? [AXUIElement] ?? []
    guard let window = windows.first, let button = attribute(window, kAXCloseButtonAttribute) else {
        print("no window to close")
        exit(1)
    }
    exit(AXUIElementPerformAction(button as! AXUIElement, kAXPressAction as CFString) == .success ? 0 : 1)
case "menu":
    for item in statusItems() { print("menu bar item: \(title(item).isEmpty ? "(an icon)" : title(item))") }
    guard let menu = openMenu() else {
        print("no menu opened")
        exit(1)
    }
    for row in children(menu) {
        let enabled = attribute(row, kAXEnabledAttribute) as? Bool ?? false
        let text = title(row)
        print("  \(text.isEmpty ? "—" : text)\(enabled ? "" : "   (a row, not a button)")")
    }
    _ = AXUIElementPerformAction(menu, kAXCancelAction as CFString)
case "click":
    guard arguments.count >= 4, let menu = openMenu() else { exit(1) }
    guard let row = children(menu).first(where: { title($0) == arguments[3] }) else {
        print("no row \(arguments[3])")
        _ = AXUIElementPerformAction(menu, kAXCancelAction as CFString)
        exit(1)
    }
    AXUIElementSetMessagingTimeout(row, 0.5)
    _ = AXUIElementPerformAction(row, kAXPressAction as CFString)
    print("picked \(arguments[3])")
default:
    exit(2)
}
