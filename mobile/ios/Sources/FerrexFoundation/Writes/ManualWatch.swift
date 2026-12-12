#if os(iOS)
import Foundation

/// A global badge and its optimistic concurrency token. These facts never
/// supply a resume position or decide whether ordinary playback completed.
struct GlobalWatchItem: Codable, Hashable, Sendable {
    let media_id: NativeWatchMedia
    let canonical_media_key: WatchKey
    let is_watched: Bool
    let completion_count: Int64
    let revision: Int64
    let last_completed_at: Int64?

    func matches(_ media: NativeWatchMedia) -> Bool {
        media_id == media && canonical_media_key.matches(media) && completion_count >= 0 && revision >= 0
    }
}

struct ManualWatch: JournalFamily {
    static let name = "manual.v1"
    var name: String { Self.name }

    // A successful preflight expires on restart or after suspension.
    // Preserve whether a command may have reached the server so a read
    // for another title can never discard its unknown result.
    private let worker = UUID()
    private enum Stage: Codable {
        case checked(UUID, Date, Bool)
        case dispatched
    }

    private struct Query: Encodable {
        let version = 2
        let media_ids: [NativeWatchMedia]
    }
    private struct Items: Decodable {
        let version: Int
        let items: [GlobalWatchItem]
        let watch_revision: Int64
    }

    static func query(_ media: NativeWatchMedia) throws -> NativeRequest {
        try WatchWire.request(.post, "watch/global/query", body: JournalOperation.encode(Query(media_ids: [media])))
    }

    static func item(_ media: NativeWatchMedia, from response: NativeResponse) throws -> GlobalWatchItem {
        let answer = try JournalWire.answer(Items.self, response)
        guard answer.version == 2, answer.watch_revision >= 0, answer.items.count == 1,
              let item = answer.items.first, item.matches(media) else { throw NativeRequestError.undecodable }
        return item
    }

    private struct Command: Codable, Equatable {
        struct Change: Codable, Equatable {
            let kind: String
            let media_id: NativeWatchMedia
            let expected_revision: Int64
        }
        let version: Int
        let command_id: String
        let command: Change

        init(id: UUID, target: GlobalWatchItem, watched: Bool) {
            version = 1
            command_id = id.journalID
            command = Change(kind: watched ? "mark_watched" : "mark_unwatched",
                             media_id: target.media_id, expected_revision: target.revision)
        }
    }
    private struct Intent: Codable {
        let target: GlobalWatchItem
        let watched: Bool
        let body: Data
    }
    private struct Receipt: Codable {
        let command_id: String
        let action_id: String
        let undone_action_id: String?
        let items: [GlobalWatchItem]
        let ordinary_watch_revision: Int64
        let count_delta: Int64
        let committed: Bool

        func confirms(_ intent: Intent, id: UUID) -> Bool {
            let target = intent.target
            guard committed, command_id == id.journalID, JournalWire.validID(action_id), undone_action_id == nil,
                  items.count == 1, let item = items.first, item.matches(target.media_id),
                  item.canonical_media_key == target.canonical_media_key, item.revision > target.revision,
                  item.is_watched == intent.watched, ordinary_watch_revision > 0,
                  count_delta == (intent.watched ? 1 : 0) else { return false }
            return item.completion_count - target.completion_count == count_delta
        }
    }

    /// Capture the revision the producer actually reviewed. A conflicting
    /// command must never silently rebase itself onto a newer watch count.
    static func operation(id: UUID, target: GlobalWatchItem, watched: Bool) throws -> JournalOperation {
        guard target.matches(target.media_id) else { throw JournalError.invalidOperation }
        let body = try JournalOperation.encode(Command(id: id, target: target, watched: watched))
        let intent = Intent(target: target, watched: watched, body: body)
        return try JournalOperation(id: id, family: name, stream: target.media_id.stream,
                                    payload: JournalOperation.encode(intent))
    }

    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction {
        let id = record.operation.id
        let intent = try JSONDecoder().decode(Intent.self, from: record.operation.payload)
        guard record.operation.stream == intent.target.media_id.stream, intent.target.matches(intent.target.media_id),
              try JSONDecoder().decode(Command.self, from: intent.body)
                == Command(id: id, target: intent.target, watched: intent.watched) else { throw JournalError.corrupt }
        let stage = try record.checkpoint.map { try JSONDecoder().decode(Stage.self, from: $0) }
        let dispatched: Bool
        switch stage {
        case .checked(let owner, let at, let previouslySent):
            if owner == worker, (-5...0).contains(at.timeIntervalSinceNow) {
                let request = WatchWire.request(.post, "watch/commands", body: intent.body)
                let checkpoint = try JournalOperation.encode(Stage.dispatched)
                return .send(JournalExchange(request: request, checkpoint: checkpoint) { response in
                    guard response.isSuccess else { return WatchWire.failure(response) }
                    let receipt = try JournalWire.answer(Receipt.self, response)
                    guard receipt.confirms(intent, id: id) else { return .retry }
                    return .committed(try JournalOperation.encode(receipt))
                })
            }
            dispatched = previouslySent
        case .dispatched: dispatched = true
        case nil: dispatched = false
        }

        // A rescan can change the canonical key without changing the logical
        // UUID or grant. The command only carries the UUID and revision.
        // Confirm the original key before every dispatch, including recovery.
        let query = try Self.query(intent.target.media_id)
        return .send(JournalExchange(request: query, checkpoint: record.checkpoint,
                                     unresolvedOnLoss: dispatched) { response in
            guard response.isSuccess else {
                // A failed lookup says nothing about an earlier mutation.
                return dispatched ? .unresolved : WatchWire.failure(response)
            }
            let current = try Self.item(intent.target.media_id, from: response)
            guard current.canonical_media_key == intent.target.canonical_media_key else {
                return dispatched ? .unresolved : .conflict
            }
            // Never substitute the revision from this lookup. A previous
            // delivery can itself have advanced it. The server first looks
            // up the receipt for the original command ID and body.
            return .advance(try JournalOperation.encode(Stage.checked(worker, Date(), dispatched)))
        })
    }
}
#endif
