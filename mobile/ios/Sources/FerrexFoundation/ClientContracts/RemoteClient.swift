import Foundation
import FerrexRemoteCoreFfi

/// A connection-scoped adapter. The lifecycle supplies authenticated identity;
/// Rust decodes frames, enforces handshake/revision fences and owns roster data.
@MainActor
public final class RemoteClient {
    public let context: RemoteContext
    private let core: RemoteClientHandle

    public init(context: RemoteContext, device: DeviceKey) {
        self.context = context
        core = RemoteClientHandle(context: context, device: device)
    }

    public func receive(_ data: Data, from callbackContext: RemoteContext) throws -> RemoteUpdate? {
        guard callbackContext == context else { return nil }
        // The transport must enforce the same budget before buffering the frame.
        guard data.count <= remoteMessageLimit() else {
            core.invalidate()
            throw RemoteContractError.MessageTooLarge
        }
        return try core.receive(context: callbackContext, bytes: data)
    }

    public func page(boot: String, revision: UInt64, offset: UInt64) -> RosterPage? {
        guard UUID(uuidString: boot) != nil else { return nil }
        return core.page(context: context, boot: boot, revision: revision, offset: offset)
    }

    public func close() { core.invalidate() }

    public static func encode(_ frame: ClientFrame) throws -> Data {
        try encodeRemoteClient(frame: frame)
    }
}

/// The platform player is the only source of observations. It must check current
/// ownership at execution time, including after any asynchronous dispatch.
@MainActor
public protocol RemotePlayerPort: AnyObject {
    func isCurrent(_ context: FollowContext) -> Bool
    func execute(_ action: Act, context: FollowContext)
}

/// No Swift acquisition policy: all timing, learning and completion decisions
/// come from the Rust controller used by the desktop and replay fixtures.
@MainActor
public final class RemoteFollower {
    public let context: FollowContext
    private let core: FollowHandle
    private weak var player: (any RemotePlayerPort)?

    public init(context: FollowContext, leader: PlaybackTimeline, nowServerUs: UInt64,
                lead: Lead, player: any RemotePlayerPort) {
        self.context = context
        self.player = player
        core = FollowHandle(context: context, leader: leader, nowUs: nowServerUs, lead: lead)
    }

    @discardableResult
    public func observe(from callbackContext: FollowContext, nowServerUs: UInt64,
                        sample: Sample?) -> FollowStep? {
        guard let player, player.isCurrent(context) else {
            core.cancel()
            return nil
        }
        guard let step = core.step(context: callbackContext, nowUs: nowServerUs, sample: sample) else { return nil }
        for action in step.actions {
            guard player.isCurrent(step.context) else {
                core.cancel()
                return nil
            }
            player.execute(action, context: step.context)
        }
        return step
    }

    @discardableResult
    public func retarget(from callbackContext: FollowContext, leader: PlaybackTimeline,
                         nowServerUs: UInt64) -> Bool {
        guard let player, player.isCurrent(context) else {
            core.cancel()
            return false
        }
        return core.retarget(context: callbackContext, leader: leader, nowUs: nowServerUs)
    }

    public func cancel() { core.cancel() }
}
