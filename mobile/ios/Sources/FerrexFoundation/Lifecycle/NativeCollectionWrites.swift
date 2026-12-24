#if os(iOS)
import Foundation
import FerrexConnectFfi

private extension CollectionIntent {
    init(_ command: CollectionWrite) {
        self.init(kind: command.kind, operation: command.operation, collection: command.collection, body: command.body)
    }

    var command: CollectionWrite {
        CollectionWrite(kind: kind, operation: operation, collection: collection, body: body)
    }
}

extension CollectionAuthoring {
    /// Only the shared codec interprets a request, builds the resolver
    /// envelope, computes a payload hash or accepts a server receipt.
    static let shared = CollectionAuthoring(request: { intent, scope, route in
        if intent.isBuilder {
            guard route != .outcome else { throw JournalError.invalidOperation }
            let lookup = route == .receipt
            let plan = try builderWriteRequest(command: intent.command, accountId: scope.account.journalID,
                                               serverId: scope.server.journalID, receipt: lookup)
            guard plan.path.hasPrefix("/api/v1/collections/"), plan.readOnly == lookup else {
                throw JournalError.invalidOperation
            }
            return try plan.native(content: true)
        }
        let plan = try collectionWritePlan(command: intent.command, serverId: scope.server.journalID)
        let path: String
        let body: NativeRequest.Body?
        let method: NativeRequest.Method
        switch route {
        case .submit:
            guard let verb = NativeRequest.Method(rawValue: plan.method), verb == .post || verb == .put else {
                throw JournalError.invalidOperation
            }
            method = verb
            path = plan.path
            body = .json(intent.body)
        case .receipt, .outcome:
            method = .get
            path = route == .receipt ? plan.receiptPath : plan.outcomePath
            body = nil
        case .resolve:
            method = .post
            path = plan.resolvePath
            body = .json(plan.resolveBody)
        }
        let relative = path.hasPrefix("/") ? String(path.dropFirst()) : path
        guard relative.hasPrefix("api/v1/collections/") else { throw JournalError.invalidOperation }
        return NativeRequest(method, path: relative, body: body, evidence: [.reachability, .accessRefusal],
                             maximumResponseBytes: 1024 * 1024)
    }, decode: { intent, scope, route, response in
        let answer: CollectionWriteResult
        if intent.isBuilder {
            answer = try decodeBuilderReceipt(command: intent.command, accountId: scope.account.journalID,
                serverId: scope.server.journalID, status: UInt16(clamping: response.status),
                retryAfter: response.header("retry-after"), body: response.body)
        } else {
            answer = try decodeCollectionWrite(command: intent.command, accountId: scope.account.journalID,
                serverId: scope.server.journalID, outcome: route == .outcome || route == .resolve,
                status: UInt16(clamping: response.status), retryAfter: response.header("retry-after"), body: response.body)
        }
        switch answer.state {
        case .unresolved: return .unresolved
        case .rejected: return .conflict
        case .committed:
            guard let id = answer.collectionId, let revision = answer.resultRevision else {
                throw NativeRequestError.undecodable
            }
            return .committed(collectionID: id, revision: revision, available: answer.available)
        }
    })
}

extension NativeAuthorityOwner {
    /// Capture the verified identity at the time the editor opens and keep
    /// the same operation UUID until this save has a terminal outcome.
    public func enqueueCollection(_ command: CollectionWrite,
                                  for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus {
        guard identity.scope == .full else { throw NativeRequestError.notReady }
        let binding = try writes.require(identity)
        let intent = CollectionIntent(command)
        let operation = try await Task.detached(priority: .userInitiated) {
            try CollectionAuthoring.shared.operation(intent, in: binding.scope)
        }.value
        try Task.checkCancellation()
        guard try writes.require(identity) == binding else { throw NativeRequestError.stale }
        try writes.capture(operation, binding: binding, excludingPending: [CollectionAuthoring.name])
        await writes.pump.attempted(operation.id)
        guard try writes.canReadResult(binding, for: identity) else { return .pending }
        return try collectionResult(operation.id, in: binding.scope)
    }

    public func collectionStatus(_ operation: String,
                                 for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus? {
        guard identity.scope == .full else { throw NativeRequestError.notReady }
        let binding = try writes.require(identity)
        let id = try CollectionAuthoring.id(operation)
        guard let record = try writes.store.record(id, in: binding.scope) else { return nil }
        let status = try CollectionAuthoring.status(record)
        guard !record.status.settled else { return status }
        writes.pump.wake()
        await writes.pump.attempted(id)
        guard try writes.canReadResult(binding, for: identity) else { return status }
        return try collectionResult(id, in: binding.scope)
    }

    public func pendingCollectionWrites(for identity: NativeSessionIdentity) async throws -> [CollectionWrite] {
        guard identity.scope == .full else { throw NativeRequestError.notReady }
        let binding = try writes.require(identity)
        let store = writes.store
        let pending = try await Task.detached(priority: .userInitiated) {
            try store.pending(CollectionAuthoring.name, in: binding.scope).map(CollectionAuthoring.intent)
        }.value
        guard try writes.require(identity) == binding else { throw NativeRequestError.stale }
        return pending.map(\.command)
    }

    /// Call only for an explicit user request to resolve. Unlike a result
    /// check, this can commit an edit on an opted-in server.
    public func resolveCollection(_ operation: String,
                                  for identity: NativeSessionIdentity) async throws -> NativeCollectionWriteStatus {
        guard identity.scope == .full else { throw NativeRequestError.notReady }
        let binding = try writes.require(identity)
        let id = try CollectionAuthoring.id(operation)
        guard let record = try writes.store.record(id, in: binding.scope) else { throw JournalError.invalidOperation }
        let status = try CollectionAuthoring.status(record)
        guard status == .unresolved else { return status }
        if try CollectionAuthoring.intent(record).isBuilder {
            let action = try CollectionAuthoring.shared.retryBuilder(record, in: binding.scope)
            try Task.checkCancellation()
            try await writes.pump.perform(action, for: binding)
            guard try writes.canReadResult(binding, for: identity) else { return .unresolved }
            return try collectionResult(id, in: binding.scope)
        }
        let capabilities = try await send(CollectionAuthoring.capabilities)
        guard try writes.require(identity) == binding else { throw NativeRequestError.stale }
        guard try CollectionAuthoring.supportsResolution(capabilities) else { return .unresolved }
        let action = try await Task.detached(priority: .userInitiated) {
            try CollectionAuthoring.shared.resolution(record, in: binding.scope, capabilities: capabilities)
        }.value
        try Task.checkCancellation()
        guard try writes.require(identity) == binding else { throw NativeRequestError.stale }
        try await writes.pump.perform(action, for: binding)
        guard try writes.canReadResult(binding, for: identity) else { return .unresolved }
        return try collectionResult(id, in: binding.scope)
    }

    private func collectionResult(_ id: UUID, in scope: WriteScope) throws -> NativeCollectionWriteStatus {
        guard let record = try writes.store.record(id, in: scope) else { throw JournalError.superseded }
        return try CollectionAuthoring.status(record)
    }
}
#endif
