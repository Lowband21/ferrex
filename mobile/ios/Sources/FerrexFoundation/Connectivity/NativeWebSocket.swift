#if os(iOS)
import Foundation

/// A WebSocket bound to the session generation it was opened under.
///
/// The owner retires it synchronously when that session ends or is replaced
/// (sign-out, another account or server, background, path change); from then
/// on every call throws `NativeRequestError.stale` and nothing late is
/// delivered. It has no printable URL and never exposes its task.
@MainActor
public final class NativeWebSocket: CustomStringConvertible, CustomDebugStringConvertible {
    /// URLSession tasks are thread-safe; the box only lets the task cross into
    /// Foundation's callbacks without exposing it.
    private final class Channel: @unchecked Sendable {
        let task: URLSessionWebSocketTask
        init(_ task: URLSessionWebSocketTask) { self.task = task }
        func cancel(_ code: URLSessionWebSocketTask.CloseCode) { task.cancel(with: code, reason: nil) }
    }

    private enum End { case closed, retired }
    private let channel: Channel
    private let isCurrent: @MainActor () -> Bool
    private var end: End?

    init(task: URLSessionWebSocketTask, isCurrent: @escaping @MainActor () -> Bool) {
        channel = Channel(task)
        self.isCurrent = isCurrent
    }

    deinit { channel.cancel(.goingAway) }

    /// Still bound to the current session and not closed.
    public var isOpen: Bool { end == nil && isCurrent() }
    /// Closed by the caller or retired by the owner.
    var isFinished: Bool { end != nil }

    public func send(_ message: NativeWebSocketMessage) async throws {
        try requireOpen()
        do { try await Self.send(message, on: channel) }
        catch { try requireOpen(); throw error }
        try requireOpen()
    }

    /// The next message. Throws `.closed` when the socket ends or was closed,
    /// `.rejected` when the upgrade was refused, and `.stale` once the session
    /// it was opened under ended, even for a receive already waiting.
    public func receive() async throws -> NativeWebSocketMessage {
        try requireOpen()
        let message: NativeWebSocketMessage
        do { message = try await Self.receive(on: channel) }
        catch { try requireOpen(); throw error }
        try requireOpen()
        return message
    }

    /// Completes when the peer answers a ping, which also proves the upgrade.
    public func ping() async throws {
        try requireOpen()
        do { try await Self.ping(on: channel) }
        catch { try requireOpen(); throw error }
        try requireOpen()
    }

    public func close() {
        guard end == nil else { return }
        end = .closed
        channel.cancel(.normalClosure)
    }

    /// The owner's synchronous fence.
    func retire() {
        guard end == nil else { return }
        end = .retired
        channel.cancel(.goingAway)
    }

    private func requireOpen() throws {
        switch end {
        case .closed?: throw NativeRequestError.closed
        case .retired?: throw NativeRequestError.stale
        case nil:
            guard isCurrent() else {
                retire()
                throw NativeRequestError.stale
            }
        }
    }

    nonisolated public var description: String { "NativeWebSocket([REDACTED])" }
    nonisolated public var debugDescription: String { description }

    private nonisolated static func failure(_ channel: Channel) -> NativeRequestError {
        if let response = channel.task.response as? HTTPURLResponse, response.statusCode != 101 {
            return .rejected(status: response.statusCode)
        }
        return .closed
    }

    private nonisolated static func receive(on channel: Channel) async throws -> NativeWebSocketMessage {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<NativeWebSocketMessage, any Error>) in
                channel.task.receive { result in
                    switch result {
                    case .success(let message):
                        switch message {
                        case .string(let text): continuation.resume(returning: .text(text))
                        case .data(let data): continuation.resume(returning: .binary(data))
                        @unknown default: continuation.resume(throwing: NativeRequestError.unsupportedMessage)
                        }
                    case .failure:
                        continuation.resume(throwing: failure(channel))
                    }
                }
            }
        } onCancel: {
            channel.cancel(.goingAway)
        }
    }

    private nonisolated static func send(_ message: NativeWebSocketMessage, on channel: Channel) async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                let frame: URLSessionWebSocketTask.Message
                switch message {
                case .text(let text): frame = .string(text)
                case .binary(let data): frame = .data(data)
                }
                channel.task.send(frame) { error in
                    if error == nil { continuation.resume() } else { continuation.resume(throwing: failure(channel)) }
                }
            }
        } onCancel: {
            channel.cancel(.goingAway)
        }
    }

    private nonisolated static func ping(on channel: Channel) async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                channel.task.sendPing { error in
                    if error == nil { continuation.resume() } else { continuation.resume(throwing: failure(channel)) }
                }
            }
        } onCancel: {
            channel.cancel(.goingAway)
        }
    }
}
#endif
