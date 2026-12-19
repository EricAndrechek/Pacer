import Carbon
import PacerCore

/// ⌥⌘P, from whichever app one is in. SwiftUI's shortcuts work only in the app in front, and
/// Carbon's are the only others there are.
@MainActor
final class HotkeyManager {

    static let shared = HotkeyManager()

    private var pressed: (@MainActor () -> Void)?

    private init() {}

    /// Once, for as long as the app runs. If another app has the shortcut already, that one keeps
    /// it and the menu bar is still there.
    func register(_ pressed: @escaping @MainActor () -> Void) {
        guard self.pressed == nil else { return }
        self.pressed = pressed

        // First the handler, so that a press has somewhere to go. A C function: it can hold
        // nothing, so it asks the one instance.
        var kind = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let handling = InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
            Task { @MainActor in HotkeyManager.shared.pressed?() }
            return noErr
        }, 1, &kind, nil, nil)
        guard handling == noErr else {
            return Log.write("Hotkey", "InstallEventHandler failed (status=\(handling))")
        }

        var registered: EventHotKeyRef?
        let status = RegisterEventHotKey(
            UInt32(kVK_ANSI_P), UInt32(cmdKey | optionKey),
            EventHotKeyID(signature: OSType(0x5043_5231) /* PCR1 */, id: 1),
            GetApplicationEventTarget(), 0, &registered
        )
        Log.write("Hotkey", status == noErr ? "registered ⌥⌘P" : "RegisterEventHotKey failed (status=\(status))")
    }
}
