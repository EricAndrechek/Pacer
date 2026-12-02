import Testing
@testable import PacerCore

@Suite("HangIdleMain")
struct HangIdleMainTests {
    let idleTop: [String?] = ["mach_msg2_trap", "mach_msg2_internal", "mach_msg_overwrite", "mach_msg",
                              "__CFRunLoopServiceMachPort", "__CFRunLoopRun", "CFRunLoopRunSpecific",
                              "RunCurrentEventLoopInMode", "main"]

    @Test func idleRunLoopIsIdle() {
        #expect(HangIdleMain.isIdle(innermostFirst: idleTop))
    }

    @Test func shorterMachMessageRunStillIdle() {
        #expect(HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap", "mach_msg", "__CFRunLoopServiceMachPort",
                                                     "__CFRunLoopRun"]))
    }

    @Test func swiftUIOnTopIsBusy() {
        #expect(!HangIdleMain.isIdle(innermostFirst: ["AG::Graph::update_attribute", "AG::Graph::UpdateStack::update",
                                                      "__CFRunLoopServiceMachPort", "__CFRunLoopRun"]))
        // Idle frames further down do not make a busy thread idle.
        #expect(!HangIdleMain.isIdle(innermostFirst: ["$s7SwiftUI4ViewP4body"] + idleTop.compactMap { $0 }))
    }

    @Test func sqlitePreadOnTopIsBusy() {
        #expect(!HangIdleMain.isIdle(innermostFirst: ["pread", "unixRead", "sqlite3PagerGet", "sqlite3_step",
                                                      "__CFRunLoopServiceMachPort", "__CFRunLoopRun"]))
    }

    @Test func emptyOrShortStackIsBusy() {
        #expect(!HangIdleMain.isIdle(innermostFirst: []))
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap"]))
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap", "mach_msg2_internal", "mach_msg"]))
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg", "__CFRunLoopServiceMachPort"]))
        #expect(!HangIdleMain.isIdle(innermostFirst: [nil, nil, nil, nil]))
    }

    @Test func runLoopFramesWithoutTheWaitOnTopAreBusy() {
        #expect(!HangIdleMain.isIdle(innermostFirst: ["__CFRunLoopServiceMachPort", "__CFRunLoopRun", "main"]))
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap", "mach_msg", "CA::Transaction::commit",
                                                      "__CFRunLoopRun", "main"]))
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap", "mach_msg", "__CFRunLoopServiceMachPort",
                                                      "CA::Transaction::commit", "main"]))
    }

    @Test func unnamedFrameInTheIdleRunIsBusy() {
        #expect(!HangIdleMain.isIdle(innermostFirst: ["mach_msg2_trap", nil, "mach_msg",
                                                      "__CFRunLoopServiceMachPort", "__CFRunLoopRun"]))
    }

    @Test func framesAreReadInnermostLast() {
        let outermostFirst = idleTop.reversed().map { HangFingerprint.Frame(function: $0) }
        #expect(HangIdleMain.isIdle(frames: outermostFirst))
        #expect(!HangIdleMain.isIdle(frames: Array(outermostFirst.reversed())))
        #expect(!HangIdleMain.isIdle(frames: []))
    }

    @Test func addressesAreResolvedWhenNamesAreMissing() {
        let names: [UInt: String] = [100: "mach_msg2_trap", 199: "mach_msg", 299: "__CFRunLoopServiceMachPort",
                                     399: "__CFRunLoopRun"]
        let frames = [399, 299, 199].map { HangFingerprint.Frame(address: $0 + 1) }
            + [HangFingerprint.Frame(address: 100)]
        #expect(HangIdleMain.isIdle(frames: frames, symbolName: { names[$0] }))
        #expect(!HangIdleMain.isIdle(frames: frames, symbolName: { _ in nil }))
    }

    private func stack(_ innermostFirst: [String], inApp: Set<String> = []) -> [HangFingerprint.Frame] {
        innermostFirst.reversed().map { HangFingerprint.Frame(function: $0, inApp: inApp.contains($0)) }
    }

    @Test func plainIdleStackWithOnlyTheEntryPointIsIdle() {
        let names = idleTop.compactMap { $0 }
        #expect(HangIdleMain.isIdle(frames: stack(names, inApp: ["main"])))
    }

    @Test func nestedRunLoopIsNotIdle() {
        let names = ["mach_msg2_trap", "mach_msg", "__CFRunLoopServiceMachPort", "__CFRunLoopRun",
                     "CFRunLoopRunSpecific", "AEProcessMessage", "__CFRunLoopDoSource0", "__CFRunLoopRun",
                     "CFRunLoopRunSpecific", "main"]
        #expect(!HangIdleMain.isIdle(frames: stack(names, inApp: ["main"])))
    }

    @Test func idleTopWithAPacerFrameBelowIsNotIdle() {
        let names = ["mach_msg2_trap", "mach_msg", "__CFRunLoopServiceMachPort", "__CFRunLoopRun",
                     "CFRunLoopRunSpecific", "$s5Pacer11SomeHandler4sendyyF", "main"]
        #expect(!HangIdleMain.isIdle(frames: stack(names, inApp: ["main", "$s5Pacer11SomeHandler4sendyyF"])))
    }
}
