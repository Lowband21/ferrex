#if os(iOS)
import Foundation
import FerrexConnectFfi

/// The ordinary progress read the user saw. Keep the server's floating
/// point precision, including completed rows with position and duration 0.
public struct NativeSavedProgress: Codable, Hashable, Sendable {
    let position: Double
    let duration: Double
    let completed: Bool

    public init(position: Double, duration: Double, completed: Bool) {
        self.position = position
        self.duration = duration
        self.completed = completed
    }
}

/// DELETE has no command ID, expected revision, or receipt. Before sending,
/// confirm the reviewed row still exists. After possible delivery only a
/// read is safe. A row still present then needs a new user decision.
struct ClearProgress: JournalFamily {
    static let name = "clear.v1"
    var name: String { Self.name }
    func supports(_ scope: WriteScope) -> Bool { true }

    private struct Intent: Codable {
        let media: NativeWatchMedia
        let expected: NativeSavedProgress
    }
    // A preflight belongs to this worker and expires even if the process
    // survived a long suspension. Verification after a possible DELETE is
    // permanent until readback has settled the outcome.
    private let worker = UUID()
    private enum Stage: Codable { case ready(UUID, Date), verifying }

    static func operation(id: UUID, media: NativeWatchMedia, expected: NativeSavedProgress) throws -> JournalOperation {
        let intent = Intent(media: media, expected: expected)
        return try JournalOperation(id: id, family: name, stream: media.stream, payload: JournalOperation.encode(intent))
    }

    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction {
        let intent = try JSONDecoder().decode(Intent.self, from: record.operation.payload)
        guard record.operation.stream == intent.media.stream else { throw JournalError.corrupt }
        let id = intent.media.logical.journalID
        let stage = try record.checkpoint.map { try JSONDecoder().decode(Stage.self, from: $0) }
        if case .ready(let owner, let readAt) = stage, owner == worker,
           (-5...0).contains(readAt.timeIntervalSinceNow) {
            let request = WatchWire.request(.delete, "watch/progress/" + id)
            return .send(JournalExchange(request: request, checkpoint: try JournalOperation.encode(Stage.verifying)) { response in
                if response.status == 204 { return .committed(Data()) }
                // Even an internal error can follow the deletion, e.g. a
                // failed shelf invalidation. Keep the readback marker.
                return .retry
            })
        }
        let request = WatchWire.request(.get, "media/" + id + "/progress")
        return .send(JournalExchange(request: request, checkpoint: record.checkpoint) { response in
            guard response.status == 200 else {
                if response.status == 404 || response.status == 410 { return .conflict }
                return .retry
            }
            // The shared decoder accepts an absent data field for reads.
            // For a mutation only an explicit data:null proves absence.
            guard let envelope = try JSONSerialization.jsonObject(with: response.body) as? [String: Any],
                  envelope["data"] != nil, envelope["error"] == nil || envelope["error"] is NSNull else {
                return .retry
            }
            let row = try decodeMediaProgress(requestedMediaId: id, status: 200,
                                              retryAfter: response.header("retry-after"), body: response.body)
            guard let row else { return .committed(Data()) }
            let saved = NativeSavedProgress(position: Double(row.positionSeconds), duration: Double(row.durationSeconds),
                                            completed: row.isCompleted)
            if case .verifying = stage { return .conflict }
            guard saved == intent.expected else { return .conflict }
            return .advance(try JournalOperation.encode(Stage.ready(worker, Date())))
        })
    }
}
#endif
