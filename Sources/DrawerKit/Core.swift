import CDrawer
import Foundation
import Synchronization

/// The Rust core, one method per call. Every call blocks a thread until the core is done, so it
/// always runs on the concurrent pool, never on the caller's actor.
///
/// Requests and answers are JSON with snake_case keys; `crates/drawer-ffi/src/api.rs` lists the
/// methods.
public enum Core {
    /// Runs `method` and decodes its answer.
    ///
    /// - Parameter progress: told how far a long task is, from any thread. Cancelling the
    ///   calling task stops the core at its next progress report; the call then throws
    ///   ``DrawerError`` with kind ``DrawerError/Kind/cancelled``.
    @concurrent
    public static func call<Answer: Decodable & Sendable>(
        _ method: String,
        _ request: some Encodable & Sendable,
        as type: Answer.Type = Answer.self,
        progress: ProgressHandler? = nil
    ) async throws -> Answer {
        let json = try encoder.encode(request)
        let reporter = ProgressReporter(handler: progress)
        let text = try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return run(method, String(decoding: json, as: UTF8.self), reporter)
        } onCancel: {
            reporter.cancel()
        }
        return try decode(text, as: Answer.self)
    }

    /// Runs a method that takes no request.
    public static func call<Answer: Decodable & Sendable>(
        _ method: String,
        as type: Answer.Type = Answer.self
    ) async throws -> Answer {
        try await call(method, Empty(), as: type)
    }

    /// Decodes an answer of the core: the value under `ok`, or the error under `error`.
    static func decode<Answer: Decodable>(_ text: String, as type: Answer.Type) throws -> Answer {
        let envelope: Envelope<Answer>
        do {
            envelope = try decoder.decode(Envelope<Answer>.self, from: Data(text.utf8))
        } catch {
            throw DrawerError(kind: .internal, message: "The core gave an answer the app cannot read: \(error)")
        }
        if let failure = envelope.error { throw DrawerError(failure) }
        guard let value = envelope.ok else {
            throw DrawerError(kind: .internal, message: "The core gave no answer.")
        }
        return value
    }

    private static func run(_ method: String, _ request: String, _ reporter: ProgressReporter) -> String {
        let context = Unmanaged.passRetained(reporter)
        defer { context.release() }
        let callback: DrawerProgress = { context, done, total in
            guard let context else { return true }
            return Unmanaged<ProgressReporter>.fromOpaque(context).takeUnretainedValue().report(done, total)
        }
        guard let answer = drawer_call(method, request, callback, context.toOpaque()) else {
            return #"{"error":{"kind":"internal","message":"The core gave no answer."}}"#
        }
        defer { drawer_free(answer) }
        return String(cString: answer)
    }

    static let encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        return encoder
    }()

    static let decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    /// The request of a method that takes none.
    public struct Empty: Codable, Sendable {
        public init() {}
    }

    private struct Envelope<Value: Decodable>: Decodable {
        var ok: Value?
        var error: Failure?
    }
}

/// Told how far a long task is: work done and the total, in the task's own unit (bytes for a
/// copy, covers for a cover download). Called from the core's thread.
public typealias ProgressHandler = @Sendable (_ done: UInt64, _ total: UInt64) -> Void

/// Passes progress from the core's thread to the handler, and the wish to stop back.
///
/// The core may report thousands of times a second; the handler hears at most every 1/20 s,
/// plus the first and the last report, so the UI is not flooded.
final class ProgressReporter: Sendable {
    private struct State {
        var cancelled = false
        var lastReport: ContinuousClock.Instant?
    }

    private let handler: ProgressHandler?
    private let state = Mutex(State())
    private static let interval = Duration.milliseconds(50)

    init(handler: ProgressHandler?) {
        self.handler = handler
    }

    func cancel() {
        state.withLock { $0.cancelled = true }
    }

    /// Returns whether the core should go on.
    func report(_ done: UInt64, _ total: UInt64) -> Bool {
        let now = ContinuousClock.now
        let (goOn, tell) = state.withLock { state -> (Bool, Bool) in
            if state.cancelled { return (false, false) }
            let due = state.lastReport.map { now - $0 >= Self.interval } ?? true
            let tell = due || done >= total
            if tell { state.lastReport = now }
            return (true, tell)
        }
        if tell { handler?(done, total) }
        return goOn
    }
}
