#if os(iOS)
import Foundation

/// A capability for the exact item, grant, and revision the user reviewed.
/// Keep it in that page's snapshot. Replacing a session invalidates it.
public struct NativeWatchTarget: Hashable, Sendable {
    public let media: NativeWatchMedia
    fileprivate let binding: WriteBinding
    fileprivate let operation: UUID
    fileprivate let progress: NativeSavedProgress?
    fileprivate let global: GlobalWatchItem?
    public let pending: Bool
    public let deferred: Bool
    public let needsReview: Bool
    public let playbackPending: Bool
    public let playbackNeedsReview: Bool

    public var isWatched: Bool? { global?.is_watched }
    public var hasProgress: Bool { progress != nil }
}

public enum NativeWatchChange: Equatable, Sendable {
    case markWatched, markUnwatched, clearProgress, retry
}

public enum NativeWatchWriteStatus: Equatable, Sendable {
    case pending, committed, conflict, rejected(Int)
}

extension NativeAuthorityOwner {
    private static let watchFamilies = [ManualWatch.name, ClearProgress.name]

    /// A missing global row or an unsupported watch API must not take
    /// ordinary progress and its safe clear operation away from the user.
    public func watchTarget(_ media: NativeWatchMedia, progress: NativeSavedProgress?,
                            for identity: NativeSessionIdentity) async throws -> NativeWatchTarget {
        let binding = try writes.require(identity)
        var global: GlobalWatchItem?
        if binding.scope.fullLogin, let response = try? await send(ManualWatch.query(media)) {
            global = try? ManualWatch.item(media, from: response)
        }
        try Task.checkCancellation()
        guard try writes.require(identity) == binding else { throw NativeRequestError.stale }
        let last = try writes.store.latest(media.stream, among: Self.watchFamilies, in: binding.scope)
        let outstanding = last.flatMap { $0.status.settled ? nil : $0 }
        let viewing = try writes.store.latest(media.stream, among: [OrdinaryViewing.name], in: binding.scope)
        func needsReview(_ row: JournalRecord?) -> Bool {
            switch row?.status {
            case .conflict, .rejected, .unresolved: true
            default: false
            }
        }
        return NativeWatchTarget(media: media, binding: binding,
                                 operation: outstanding?.operation.id ?? UUID(), progress: progress, global: global,
                                 pending: outstanding != nil, deferred: outstanding?.retryAt != nil,
                                 needsReview: needsReview(last), playbackPending: viewing?.status.settled == false,
                                 playbackNeedsReview: needsReview(viewing))
    }

    /// Enqueue before awaiting HTTP. Retrying a pending change only wakes
    /// the original operation and honors server backoff. A second producer
    /// cannot enqueue a competing change while the outcome is unknown.
    public func enqueueWatch(_ change: NativeWatchChange, on target: NativeWatchTarget,
                             for identity: NativeSessionIdentity) async throws -> NativeWatchWriteStatus {
        let binding = try writes.require(identity)
        guard binding == target.binding else { throw NativeRequestError.stale }
        let id = target.operation
        let operation: JournalOperation?
        switch change {
        case .markWatched, .markUnwatched:
            guard binding.scope.fullLogin, !target.pending, let global = target.global, global.is_watched != (change == .markWatched)
            else { throw JournalError.invalidOperation }
            operation = try ManualWatch.operation(id: id, target: global, watched: change == .markWatched)
        case .clearProgress:
            guard !target.pending, let progress = target.progress else { throw JournalError.invalidOperation }
            operation = try ClearProgress.operation(id: id, media: target.media, expected: progress)
        case .retry:
            guard target.pending else { throw JournalError.invalidOperation }
            operation = nil
        }
        if let operation {
            try writes.capture(operation, binding: binding, excludingPending: Self.watchFamilies)
        } else {
            writes.pump.wake()
        }
        await writes.pump.attempted(id)
        guard try writes.canReadResult(binding, for: identity) else { return .pending }
        guard let record = try writes.store.record(id, in: binding.scope),
              record.operation.stream == target.media.stream, Self.watchFamilies.contains(record.operation.family)
        else { throw JournalError.superseded }
        switch record.status {
        case .committed: return .committed
        case .conflict: return .conflict
        case .rejected(let status): return .rejected(status)
        case .pending, .unresolved: return .pending
        }
    }
}
#endif
