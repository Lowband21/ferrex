#if os(iOS)
import Foundation

/// A problem with saving changes never withdraws the media lease.
public enum NativeWriteIssue: Equatable, Sendable {
    case storageUnavailable
    case conflict
    case rejected(status: Int)
}

/// The session owner's single journal. A grant still usable during an
/// outage may accept local work. Dispatch always requires Ready again.
@MainActor
final class NativeWrites {
    let store: JournalStore
    weak var owner: NativeAuthorityOwner?
    private(set) var admitted: WriteBinding?
    // Captured pages from a retired login cannot enqueue new work. A fresh
    // login under the same stable grant can still recover committed intents.
    private var verifiedLogin: UUID?

    init(directory: URL) {
        store = JournalStore(directory: directory)
    }

    private(set) lazy var pump: JournalPump = {
        let replay = JournalReplay(store: store, families: [
            OrdinaryViewing(), ManualWatch(), ClearProgress(), CollectionAuthoring.shared
        ])
        let pump = JournalPump(replay: replay) { [weak self] request, expected in
            guard let self, let owner = self.owner, self.admitted == expected,
                  owner.sessionGeneration == expected.generation, owner.nativelyVerified,
                  let identity = owner.session.state.identity, identity.deviceSessionID == self.verifiedLogin,
                  identity.loginGeneration == expected.loginGeneration,
                  try WriteScope(identity) == expected.scope else {
                throw NativeRequestError.stale
            }
            return try await owner.send(request, retryAfterRotation: request.method == .get)
        }
        pump.didSettle = { [weak self] record, binding in
            guard let self, self.admitted == binding, let session = self.owner?.session else { return }
            switch record.status {
            case .conflict: session.writeIssue = .conflict
            case .rejected(let status): session.writeIssue = .rejected(status: status)
            default: break
            }
            // The player already refreshes after close. Also refresh visible
            // pages when a command or a delayed final sample settles later.
            if record.operation.family == OrdinaryViewing.name {
                let event = try? JSONDecoder().decode(ViewingEvent.self, from: record.operation.payload)
                // A crash may leave only a heartbeat. Refresh once the last
                // recovered observation for that item finishes off-player.
                if event?.terminal == .heartbeat {
                    guard self.owner?.playback.request == nil,
                          let last = try? self.store.latest(record.operation.stream, among: [OrdinaryViewing.name],
                                                            in: binding.scope),
                          last.status.settled else { return }
                }
            } else if record.operation.family != ManualWatch.name && record.operation.family != ClearProgress.name {
                return
            }
            session.watchRevision &+= 1
        }
        pump.didDefer = { [weak self] record, binding in
            guard let self, self.admitted == binding, let session = self.owner?.session,
                  record.operation.family == ManualWatch.name || record.operation.family == ClearProgress.name else { return }
            session.watchRevision &+= 1
        }
        pump.storageFailed = { [weak self] in self?.owner?.session.writeIssue = .storageUnavailable }
        return pump
    }()

    func followSession() {
        guard let owner else { return }
        if owner.nativelyVerified, let identity = owner.session.state.identity,
           let generation = owner.sessionGeneration, let scope = try? WriteScope(identity) {
            let next = WriteBinding(scope: scope, generation: generation, loginGeneration: identity.loginGeneration)
            if admitted != next { owner.session.writeIssue = nil }
            verifiedLogin = identity.deviceSessionID
            admitted = next
            pump.bind(next)
        } else {
            if owner.sessionGeneration != admitted?.generation || owner.lifetime?.isCurrent != true {
                verifiedLogin = nil
                admitted = nil
                owner.session.writeIssue = nil
            }
            if let binding = pump.binding, binding.generation == owner.sessionGeneration {
                pump.pause()
            } else {
                pump.bind(nil)
            }
        }
    }

    func require(_ identity: NativeSessionIdentity) throws -> WriteBinding {
        guard let owner, let admitted, owner.lifetime?.isCurrent == true, verifiedLogin == identity.deviceSessionID,
              owner.sessionGeneration == admitted.generation, admitted.generation.epoch == identity.authority.epoch,
              admitted.loginGeneration == identity.loginGeneration,
              try WriteScope(identity) == admitted.scope else { throw NativeRequestError.stale }
        return admitted
    }

    /// Rotation can temporarily withdraw the native permit while preserving
    /// the same session generation. A saved intent is still pending during
    /// that interval. Never publish a receipt until the grant is bound again.
    func canReadResult(_ expected: WriteBinding, for identity: NativeSessionIdentity) throws -> Bool {
        guard let owner, owner.sessionGeneration == expected.generation else { throw NativeRequestError.stale }
        guard admitted != nil, owner.lifetime?.isCurrent == true else { return false }
        guard try require(identity) == expected else { throw NativeRequestError.stale }
        return true
    }

    /// PIN sessions can still play. The server disallows identified
    /// viewings, so these sessions never start a local viewing chain.
    var viewingBinding: WriteBinding? {
        guard let admitted, admitted.scope.fullLogin else { return nil }
        return admitted
    }

    /// Small synchronous capture ensures suspension immediately after a
    /// player command cannot overtake its local commit. All HTTP is async.
    func capture(_ operation: JournalOperation, binding: WriteBinding, excludingPending families: [String] = []) throws {
        guard admitted == binding else { throw NativeRequestError.stale }
        guard pump.replay.supports(operation.family, in: binding.scope) else { throw NativeRequestError.notReady }
        try store.enqueue(operation, in: binding.scope, excludingPending: families)
        pump.wake()
    }
}
#endif
