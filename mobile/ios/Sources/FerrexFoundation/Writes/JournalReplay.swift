#if os(iOS)
import Foundation

/// A family translates its own durable intent into bounded, credential-free
/// requests and validates its own receipts. No closure, bearer or route is
/// needed on disk. Install the same family before resuming after relaunch.
protocol JournalFamily: Sendable {
    var name: String { get }
    func supports(_ scope: WriteScope) -> Bool
    func prepare(_ record: JournalRecord, previous: JournalStatus?, scope: WriteScope) throws -> JournalAction
}

extension JournalFamily {
    /// Each new write family requires full login until explicitly allowed.
    func supports(_ scope: WriteScope) -> Bool { scope.fullLogin }
}

enum JournalAction: Sendable {
    case send(JournalExchange)
    /// For example, an observation whose begin or predecessor was rejected.
    case conflict
}

struct JournalExchange: Sendable {
    let request: NativeRequest
    /// Protocol state to recover if this request gets no answer. A clear
    /// changes to readback here. An identified command keeps its exact body.
    let checkpoint: Data?
    /// Some operations may only be read back after a possible delivery.
    /// For those, even the absence of a response needs a visible outcome.
    let unresolvedOnLoss: Bool
    let receive: @Sendable (NativeResponse) throws -> JournalDecision

    init(request: NativeRequest, checkpoint: Data?, unresolvedOnLoss: Bool = false,
         receive: @escaping @Sendable (NativeResponse) throws -> JournalDecision) {
        self.request = request
        self.checkpoint = checkpoint
        self.unresolvedOnLoss = unresolvedOnLoss
        self.receive = receive
    }
}

enum JournalDecision: Sendable {
    case advance(Data)
    case committed(Data)
    case conflict
    case rejected(Int)
    case unresolved
    case retry
}

struct JournalAttempt: Sendable {
    let scope: WriteScope
    let record: JournalRecord
    let exchange: JournalExchange
}

enum JournalStep: Sendable {
    case idle(until: Date?)
    case settled(JournalRecord)
    case dispatch(JournalAttempt)
}

/// Disk work and protocol codecs stay off the main actor. Prepare and
/// complete are synchronous actor turns separated by a cancellable exchange.
/// Enqueue is independent of a stalled server.
actor JournalReplay {
    let store: JournalStore
    private let families: [String: any JournalFamily]

    init(store: JournalStore, families: [any JournalFamily]) {
        self.store = store
        self.families = Dictionary(uniqueKeysWithValues: families.map { ($0.name, $0) })
    }

    nonisolated func supports(_ family: String, in scope: WriteScope) -> Bool {
        families[family]?.supports(scope) == true
    }

    func next(in scope: WriteScope, now: Date) throws -> JournalStep {
        let allowed = families.values.filter { $0.supports(scope) }.map(\.name)
        guard let record = try store.head(in: scope, now: now, families: allowed) else {
            return .idle(until: nil)
        }
        if let due = record.retryAt, due > now, due.timeIntervalSince(now) <= Self.maxDelay {
            return .idle(until: due)
        }
        guard let family = families[record.operation.family] else { throw JournalError.invalidOperation }
        let previous = try record.operation.previous.flatMap { try store.record($0, in: scope)?.status }
        let action = try family.prepare(record, previous: previous, scope: scope)
        switch action {
        case .conflict:
            return .settled(try store.replace(record, in: scope) { $0.status = .conflict })
        case .send(let exchange):
            return try prepare(exchange, record: record, in: scope)
        }
    }

    /// A one-shot action supplied by a user must still win the same CAS.
    /// Its recovery checkpoint is read-only even if interrupted before send.
    func explicit(_ action: JournalAttempt, in scope: WriteScope) throws -> JournalStep {
        guard action.scope == scope, action.record.status == .unresolved,
              supports(action.record.operation.family, in: scope) else { throw JournalError.superseded }
        return try prepare(action.exchange, record: action.record, in: scope)
    }

    private func prepare(_ exchange: JournalExchange, record: JournalRecord, in scope: WriteScope) throws -> JournalStep {
        _ = try NativePreparedRequest(exchange.request)
        let prepared = try store.replace(record, in: scope) {
            $0.checkpoint = exchange.checkpoint
            $0.retryAt = nil
        }
        return .dispatch(JournalAttempt(scope: scope, record: prepared, exchange: exchange))
    }

    /// An uninterpretable success is just as uncertain as a lost connection.
    /// Never let a generic 2xx settle a command with an identified receipt.
    func complete(_ attempt: JournalAttempt, response: NativeResponse?, now: Date) throws -> JournalRecord {
        let uncertain: JournalDecision = attempt.exchange.unresolvedOnLoss ? .unresolved : .retry
        let decision = response.flatMap { try? attempt.exchange.receive($0) } ?? uncertain
        return try store.replace(attempt.record, in: attempt.scope) { record in
            switch decision {
            case .advance(let checkpoint):
                // A successful intermediate lookup is not a successful
                // mutation. Preserve backoff across repeated readback cycles.
                record.checkpoint = checkpoint
            case .committed(let receipt): record.status = .committed(receipt)
            case .conflict: record.status = .conflict
            case .rejected(let status): record.status = .rejected(status)
            case .unresolved, .retry:
                if case .unresolved = decision { record.status = .unresolved }
                record.failures = min(record.failures + 1, 30)
                let backoff = min(300, 1 << min(record.failures, 9))
                let requested = response?.header("retry-after").flatMap(Int.init) ?? 0
                let delay = min(Self.maxDelay, Double(max(backoff, requested)))
                record.retryAt = now.addingTimeInterval(delay)
            }
        }
    }

    private static let maxDelay: TimeInterval = 3_600
}
#endif
