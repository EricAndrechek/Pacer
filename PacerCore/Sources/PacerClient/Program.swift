import Foundation

/// Runs Pacer's program, `pacerd`, for what only the program does and no daemon answers: setting
/// up Claude Code, looking whether all is well, and taking in what an older Pacer kept.
///
/// It is the file that is `pacer` in a terminal, and takes the same words.
public struct PacerProgram: Sendable {
    public let file: URL
    private let environment: [String: String]

    public init(file: URL, environment: [String: String] = ProcessInfo.processInfo.environment) {
        self.file = file
        self.environment = environment
    }

    public struct Ended: Sendable, Equatable {
        public let code: Int32
        public let output: Data
        /// What it said to a person, without the spaces around it.
        public let errors: String
    }

    /// Returns when it has ended, however it did. It is not ended with the task that waits: one
    /// that is writing a file is better let finish.
    public func run(_ words: [String]) async throws -> Ended {
        try await withCheckedThrowingContinuation { continuation in
            Self.waiting.async {
                continuation.resume(with: Result { try runHere(words) })
            }
        }
    }

    private func runHere(_ words: [String]) throws -> Ended {
        let process = Process()
        process.executableURL = file
        process.arguments = words
        // So that it knows what nobody typed (`core/docs/reports.md`).
        process.environment = environment.merging(["PACER_ASKED_BY": "app"]) { _, app in app }
        process.standardInput = FileHandle.nullDevice
        let (output, errors) = (Pipe(), Pipe())
        process.standardOutput = output
        process.standardError = errors
        do {
            try process.run()
        } catch {
            throw PacerProgramError.missing
        }
        // Both at once, as a program that fills one while the other is read would stand still.
        let said = Said()
        let reading = DispatchGroup()
        Self.waiting.async(group: reading) { said.errors = errors.fileHandleForReading.readDataToEndOfFile() }
        let answer = output.fileHandleForReading.readDataToEndOfFile()
        reading.wait()
        process.waitUntilExit()
        let text = String(decoding: said.errors, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        return Ended(code: process.terminationStatus, output: answer, errors: text)
    }

    /// Written by one thread before the other looks (`DispatchGroup`).
    private final class Said: @unchecked Sendable { var errors = Data() }

    private static let waiting = DispatchQueue(label: "pacer.program", qos: .userInitiated, attributes: .concurrent)

    // MARK: - What it answers

    /// The JSON that it prints, whatever it says of how it went. Without any, what it said to a
    /// person is the error.
    func answer<Answer: Decodable>(to words: [String]) async throws -> Answer {
        let ended = try await run(words)
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let answer = try? decoder.decode(Answer.self, from: ended.output) else {
            throw PacerProgramError.failed(ended.errors)
        }
        return answer
    }
}

public enum PacerProgramError: Error, Equatable, Sendable {
    /// Not in this build of the app.
    case missing
    /// In its own words.
    case failed(String)

    /// A sentence for the person.
    public var sentence: String {
        switch self {
        case .missing: "Pacer's engine is missing from this copy of the app."
        case .failed(""): "Pacer's engine ended without saying why."
        case .failed(let why): why
        }
    }
}
