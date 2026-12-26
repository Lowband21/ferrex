import Foundation
import FerrexFoundation

/// Membership can change without a timeline revision. Room-local member IDs
/// stay here and never go to the Story endpoint.
struct StoryRoom: Equatable {
    let id: UUID
    let revision: UInt64
    let clock: UUID
    let occurrence: UUID
    let file: UUID
    let positionMS: UInt64
    let members: Set<UUID>
    let ready: Bool
}

struct StoryMeeting: Decodable {
    enum Phase: String, Decodable {
        case waiting, preparing, loading, playing, ended
        case noMatch = "no_match"
    }
    let id: UUID
    let clock_id: UUID
    let phase: Phase
    let reel: StoryReel?
    let start_us: UInt64?

    func valid(for room: StoryRoom, expected: UUID?) -> Bool {
        guard id.uuidString != "00000000-0000-0000-0000-000000000000",
              expected == nil || expected == id, clock_id == room.clock else { return false }
        switch phase {
        case .waiting, .preparing, .noMatch, .ended:
            return reel == nil && start_us == nil
        case .loading, .playing:
            guard let reel, reel.valid, reel.id == id, reel.next_offset == nil,
                  reel.moments?.isEmpty != false else { return false }
            return phase == .loading ? start_us == nil : (start_us ?? 0) > 0
        }
    }
}

extension StoryConnection {
    private struct Join: Encodable {
        let action = "join"
        let room: UUID
        let revision: UInt64
        let file_id: UUID
        let source_revision: String
        let position_ms: UInt64
        let selection: StoryMode
    }

    enum Pulse: String, Encodable { case poll, ready, leave }
    private struct Update: Encodable {
        let action: Pulse
        let id: UUID
    }

    func joinStory(_ room: StoryRoom, source: StorySource, position: UInt64,
                   selection: StoryMode) async throws -> StoryMeeting {
        guard room.ready, room.members.count >= 2, source.enabled, room.file == source.file_id,
              selection == .callback || selection == .recap,
              max(room.positionMS, position) - min(room.positionMS, position) <= 2_000 else {
            throw NativeRequestError.notReady
        }
        let join = Join(room: room.id, revision: room.revision, file_id: room.file,
                        source_revision: source.revision, position_ms: position, selection: selection)
        let answer: StoryMeeting = try await json(.json(.post, path: "api/v1/story/together",
                                                        body: join, evidence: .accessRefusal))
        guard answer.valid(for: room, expected: nil) else { throw NativeRequestError.undecodable }
        return answer
    }

    func updateStory(_ room: StoryRoom, id: UUID, _ pulse: Pulse) async throws -> StoryMeeting {
        let update = Update(action: pulse, id: id)
        let answer: StoryMeeting = try await json(.json(.post, path: "api/v1/story/together",
                                                        body: update, evidence: .accessRefusal))
        guard answer.valid(for: room, expected: id) else { throw NativeRequestError.undecodable }
        return answer
    }
}
