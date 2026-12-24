#if os(iOS)
import Foundation

/// The four fields produced by shared data, stored verbatim. In particular,
/// never decode an edit into a draft and reserialize the request for replay.
struct CollectionIntent: Codable, Equatable, Sendable {
    let kind: String
    let operation: String
    let collection: String?
    let body: Data

    /// This family has its own receipt endpoint and no generic resolver.
    var isBuilder: Bool { kind == "create_from_proposal" }
}

public enum NativeCollectionWriteStatus: Equatable, Sendable {
    case pending
    case unresolved
    case committed(collectionID: String, revision: UInt64, available: Bool)
    case conflict
}

/// At most one unsettled edit per scope, like Android. Submission is a
/// one-way transition to receipt recovery, even on a crash before send.
/// Only an explicit user decision can ask the server to apply or reject the
/// same operation. The shared contract owns paths, body validation and hashes.
struct CollectionAuthoring: JournalFamily {
    static let name = "collection.v1"
    static let stream = "collection-authoring"
    var name: String { Self.name }

    enum Route: Sendable { case submit, receipt, outcome, resolve }
    let request: @Sendable (CollectionIntent, WriteScope, Route) throws -> NativeRequest
    let decode: @Sendable (CollectionIntent, WriteScope, Route, NativeResponse) throws -> NativeCollectionWriteStatus

    private enum Stage: String, Codable { case check, receipt, outcome }
    private struct Capabilities: Decodable {
        let schema_version: Int
        let terminal_operation_resolution_v1: Bool?
    }
    private struct Receipt: Codable {
        let collectionID: String
        let revision: UInt64
        let available: Bool
    }

    static let capabilities = NativeRequest(.get, path: "api/v1/collections/authoring-capabilities",
                                            evidence: [.reachability, .accessRefusal], maximumResponseBytes: 64 * 1024)

    /// Unknown or malformed capabilities can never authorize resolution.
    static func supportsResolution(_ response: NativeResponse) throws -> Bool {
        let capabilities = try JournalWire.answer(Capabilities.self, response)
        guard capabilities.schema_version == 1 else { throw NativeRequestError.undecodable }
        return capabilities.terminal_operation_resolution_v1 == true
    }

    static func id(_ value: String) throws -> UUID {
        guard let id = UUID(uuidString: value), JournalWire.validID(value) else { throw JournalError.invalidOperation }
        return id
    }

    func operation(_ intent: CollectionIntent, in scope: WriteScope) throws -> JournalOperation {
        let id = try Self.id(intent.operation)
        // Ask shared data to validate before an invalid record could become
        // the only pending edit and block all later work.
        let submission = try request(intent, scope, .submit)
        _ = try NativePreparedRequest(submission)
        guard submission.body == .json(intent.body) else { throw JournalError.invalidOperation }
        return JournalOperation(id: id, family: name, stream: Self.stream, payload: try JournalOperation.encode(intent))
    }

    static func intent(_ record: JournalRecord) throws -> CollectionIntent {
        let operation = record.operation
        let value = try JSONDecoder().decode(CollectionIntent.self, from: operation.payload)
        guard operation.family == name, operation.stream == stream, operation.previous == nil,
              value.operation == operation.id.journalID else { throw JournalError.corrupt }
        return value
    }

    static func status(_ record: JournalRecord) throws -> NativeCollectionWriteStatus {
        guard record.operation.family == name else { throw JournalError.reusedID }
        switch record.status {
        case .pending: return .pending
        case .unresolved: return .unresolved
        case .conflict: return .conflict
        case .rejected: throw JournalError.corrupt
        case .committed(let data):
            let result = try JSONDecoder().decode(Receipt.self, from: data)
            return .committed(collectionID: result.collectionID, revision: result.revision, available: result.available)
        }
    }

    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction {
        let intent = try Self.intent(record)
        let stage = try record.checkpoint.map { try JSONDecoder().decode(Stage.self, from: $0) }
        switch stage {
        case nil:
            guard record.status == .pending else { throw JournalError.corrupt }
            return try .send(exchange(intent, scope, .submit))
        case .check:
            return .send(JournalExchange(request: Self.capabilities, checkpoint: record.checkpoint,
                                         unresolvedOnLoss: true) { response in
                let terminal = try Self.supportsResolution(response)
                return .advance(try JournalOperation.encode(terminal ? Stage.outcome : Stage.receipt))
            })
        case .receipt: return try .send(exchange(intent, scope, .receipt))
        case .outcome: return try .send(exchange(intent, scope, .outcome))
        }
    }

    /// The caller has just rechecked capabilities on this verified session.
    /// A recovered outcome GET is never promoted into a resolving POST.
    func resolution(_ record: JournalRecord, in scope: WriteScope, capabilities: NativeResponse) throws -> JournalAttempt {
        guard record.status == .unresolved, try Self.supportsResolution(capabilities) else {
            throw JournalError.invalidOperation
        }
        let intent = try Self.intent(record)
        return try JournalAttempt(scope: scope, record: record, exchange: exchange(intent, scope, .resolve))
    }

    /// Only a conscious retry may post the original idempotent creation again.
    func retryBuilder(_ record: JournalRecord, in scope: WriteScope) throws -> JournalAttempt {
        let intent = try Self.intent(record)
        guard intent.isBuilder, record.status == .unresolved else { throw JournalError.invalidOperation }
        return try JournalAttempt(scope: scope, record: record, exchange: exchange(intent, scope, .resolve))
    }

    private func exchange(_ intent: CollectionIntent, _ scope: WriteScope, _ route: Route) throws -> JournalExchange {
        let native = try request(intent, scope, route)
        switch route {
        case .submit: guard native.method == .post || native.method == .put else { throw JournalError.invalidOperation }
        case .outcome, .receipt: guard native.method == .get, native.body == nil else { throw JournalError.invalidOperation }
        case .resolve: guard native.method == .post else { throw JournalError.invalidOperation }
        }
        let recovery: Stage = intent.isBuilder ? .receipt : .check
        return try JournalExchange(request: native, checkpoint: JournalOperation.encode(recovery),
                                   unresolvedOnLoss: true) { response in
            switch try decode(intent, scope, route, response) {
            case .committed(let id, let revision, let available):
                let receipt = Receipt(collectionID: id, revision: revision, available: available)
                return .committed(try JournalOperation.encode(receipt))
            case .conflict:
                // Only a validated terminal rejection can close the edit.
                return route == .outcome || route == .resolve ? .conflict : .unresolved
            case .pending, .unresolved: return .unresolved
            }
        }
    }
}
#endif
