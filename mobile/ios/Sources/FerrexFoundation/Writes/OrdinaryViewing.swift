#if os(iOS)
import Foundation

enum ViewingTerminal: String, Codable, Sendable {
    case heartbeat, eof, stop
}

/// The first confirmed sample also prepares Begin. A load which never
/// produced a usable observation must not open or supersede a viewing.
struct ViewingEvent: Codable, Sendable {
    let media: NativeWatchMedia
    let beginID: UUID
    let replayFromBeginning: Bool
    let generation: Int64
    let sequence: Int64
    let positionMS: Int64
    let durationMS: Int64?
    let terminal: ViewingTerminal
    var channelOccurrence: UUID? = nil

    func operation(id: UUID, previous: UUID?) throws -> JournalOperation {
        guard beginID.isJournalID, beginID != id, sequence > 0, (sequence == 1) == (previous == nil), generation > 0,
              positionMS >= 0, durationMS.map({ $0 > 0 && positionMS <= $0 }) ?? true,
              terminal == .eof || positionMS > 0 else { throw JournalError.invalidOperation }
        return JournalOperation(id: id, family: OrdinaryViewing.name, stream: media.stream,
                                previous: previous, payload: try JournalOperation.encode(self))
    }
}

struct ViewingBegin: Codable, Equatable, Sendable {
    let intent: String
    let command_id: String
    let media_id: NativeWatchMedia
    let resume_viewing_id: String?

    init(_ event: ViewingEvent) {
        intent = event.replayFromBeginning ? "replay_from_beginning" : "resume"
        command_id = event.beginID.journalID
        media_id = event.media
        resume_viewing_id = nil
    }
}

/// This binding is immutable. The reporter revision advances separately.
struct ViewingBinding: Codable, Equatable, Sendable {
    let version: Int
    let viewing_id: String
    let media_id: NativeWatchMedia
    let canonical_media_key: WatchKey
    let device_id: String
    let delivery_id: String
    let server_generation: Int64
    let revision: Int64
    let progress_policy: String

    func matches(_ event: ViewingEvent, _ scope: WriteScope) -> Bool {
        version == 1 && media_id == event.media && canonical_media_key.matches(media_id)
            && device_id == scope.device.journalID && progress_policy == "ordinary"
            && JournalWire.validID(viewing_id) && JournalWire.validID(delivery_id)
            && server_generation > 0 && revision > 0
    }
}

struct ViewingObservation: Codable, Equatable, Sendable {
    let command_id: String
    let binding: ViewingBinding
    let local_engine_generation: Int64
    let event_sequence: Int64
    let position_ms: Int64
    let duration_ms: Int64?
    let terminal: ViewingTerminal
    let expected_viewing_revision: Int64

    init(_ event: ViewingEvent, id: UUID, binding: ViewingBinding, revision: Int64) {
        command_id = id.journalID
        self.binding = binding
        local_engine_generation = event.generation
        event_sequence = event.sequence
        position_ms = event.positionMS
        duration_ms = event.durationMS
        terminal = event.terminal
        expected_viewing_revision = revision
    }
}

struct ViewingReceipt: Codable, Equatable, Sendable {
    let command_id: String
    let viewing_id: String
    let accepted_event_sequence: Int64
    let viewing_revision: Int64
    let ordinary_watch_revision: Int64
    let global_watch_revision: Int64
    let completion_applied: Bool
    let playback_closed: Bool

    func confirms(_ sent: ViewingObservation) -> Bool {
        command_id == sent.command_id && viewing_id == sent.binding.viewing_id
            && accepted_event_sequence == sent.event_sequence && viewing_revision > sent.expected_viewing_revision
            && ordinary_watch_revision >= 0 && global_watch_revision >= 0
            && playback_closed == (sent.terminal != .heartbeat)
    }
}

struct OrdinaryViewing: JournalFamily {
    static let name = "viewing.v1"
    var name: String { Self.name }

    private enum Checkpoint: Codable { case begin(Data), observe(Data) }
    private struct Accepted: Codable {
        let beginID: UUID
        let generation: Int64
        let binding: ViewingBinding
        let receipt: ViewingReceipt
    }

    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction {
        let operation = record.operation
        let event = try JSONDecoder().decode(ViewingEvent.self, from: operation.payload)
        guard operation.stream == event.media.stream else { throw JournalError.invalidOperation }
        let checkpoint = try record.checkpoint.map { try JSONDecoder().decode(Checkpoint.self, from: $0) }
        let sent: ViewingObservation
        if let id = operation.previous {
            guard case .committed(let bytes) = previous else { return .conflict }
            let accepted = try JSONDecoder().decode(Accepted.self, from: bytes)
            guard accepted.beginID == event.beginID, accepted.generation == event.generation,
                  accepted.binding.matches(event, scope), accepted.receipt.command_id == id.journalID,
                  accepted.receipt.accepted_event_sequence == event.sequence - 1,
                  !accepted.receipt.playback_closed else { return .conflict }
            sent = ViewingObservation(event, id: operation.id, binding: accepted.binding,
                                      revision: accepted.receipt.viewing_revision)
        } else if case .observe(let body) = checkpoint {
            let first = try JSONDecoder().decode(ViewingObservation.self, from: body)
            guard first.binding.matches(event, scope) else { throw JournalError.corrupt }
            sent = ViewingObservation(event, id: operation.id, binding: first.binding, revision: first.binding.revision)
        } else {
            return try begin(event, operation.id, checkpoint, scope)
        }

        let body: Data
        if case .observe(let saved) = checkpoint {
            guard try JSONDecoder().decode(ViewingObservation.self, from: saved) == sent else { throw JournalError.corrupt }
            body = saved
        } else {
            body = try JournalOperation.encode(sent)
        }
        let request = WatchWire.request(.post, "watch/viewings/\(sent.binding.viewing_id)/observations", body: body)
        return .send(JournalExchange(request: request, checkpoint: try JournalOperation.encode(Checkpoint.observe(body))) { response in
            guard response.isSuccess else { return WatchWire.failure(response) }
            let receipt = try JournalWire.answer(ViewingReceipt.self, response)
            guard receipt.confirms(sent) else { return .retry }
            let accepted = Accepted(beginID: event.beginID, generation: event.generation,
                                    binding: sent.binding, receipt: receipt)
            return .committed(try JournalOperation.encode(accepted))
        })
    }

    private func begin(_ event: ViewingEvent, _ id: UUID, _ checkpoint: Checkpoint?,
                       _ scope: WriteScope) throws -> JournalAction {
        let start = ViewingBegin(event)
        let body: Data
        if case .begin(let saved) = checkpoint {
            guard try JSONDecoder().decode(ViewingBegin.self, from: saved) == start else { throw JournalError.corrupt }
            body = saved
        } else {
            body = try JournalOperation.encode(start)
        }
        var request = WatchWire.request(.post, "watch/viewings", body: body)
        if let occurrence = event.channelOccurrence {
            request.query = [.init("channel_occurrence", occurrence.uuidString.lowercased())]
        }
        return .send(JournalExchange(request: request, checkpoint: try JournalOperation.encode(Checkpoint.begin(body))) { response in
            guard response.isSuccess else { return WatchWire.failure(response) }
            let binding = try JournalWire.answer(ViewingBinding.self, response)
            guard binding.matches(event, scope) else { return .retry }
            let first = ViewingObservation(event, id: id, binding: binding, revision: binding.revision)
            return .advance(try JournalOperation.encode(Checkpoint.observe(JournalOperation.encode(first))))
        })
    }
}
#endif
