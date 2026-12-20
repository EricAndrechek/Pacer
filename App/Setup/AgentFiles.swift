import Foundation
import PacerCore

/// What agents on this Mac start Pacer with, and what they read of it.
enum AgentFiles {
    /// At each launch, as the app can have been moved or updated since. Off the main thread.
    static func follow() {
        step("the link to the program") { try ProgramLink.ofTheApp().keep() }
        step("the copy of the skill") { try SkillCopy.ofTheApp()?.renew() ?? false }
    }

    private static func step(_ what: String, _ work: () throws -> Bool) {
        do {
            if try work() { Log.write("Agents", "\(what) is this app's now") }
        } catch let error as NSError {
            Log.write("Agents", "\(what) could not be changed: \(error.domain) \(error.code)")
        }
    }
}
