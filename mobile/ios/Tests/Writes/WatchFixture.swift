#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

enum WatchFixture {
    static let movie = NativeWatchMedia(logical: UUID(uuidString: "aaaaaaaa-0000-4000-8000-0000000000ef")!, kind: .movie)
    static let episode = NativeWatchMedia(logical: UUID(uuidString: "eeeeeeee-0000-4000-8000-0000000000ef")!, kind: .episode)

    static func key(_ media: NativeWatchMedia) -> WatchKey {
        if media.kind == .movie {
            return WatchKey(kind: "movie", provider: "tmdb", movie_id: 501, series_id: nil,
                            season_number: nil, episode_number: nil)
        }
        return WatchKey(kind: "episode", provider: "tmdb", movie_id: nil, series_id: 205,
                        season_number: 0, episode_number: 3)
    }

    static func binding(_ media: NativeWatchMedia, device: UUID = JournalFixture.device) -> ViewingBinding {
        ViewingBinding(version: 1, viewing_id: UUID().journalID, media_id: media, canonical_media_key: key(media),
                       device_id: device.journalID, delivery_id: UUID().journalID, server_generation: 3,
                       revision: 7, progress_policy: "ordinary")
    }

    static func receipt(_ observation: ViewingObservation, id: String? = nil, closed: Bool? = nil) -> ViewingReceipt {
        ViewingReceipt(command_id: id ?? observation.command_id, viewing_id: observation.binding.viewing_id,
                       accepted_event_sequence: observation.event_sequence,
                       viewing_revision: observation.expected_viewing_revision + 1,
                       ordinary_watch_revision: 5, global_watch_revision: 9, completion_applied: false,
                       playback_closed: closed ?? (observation.terminal != .heartbeat))
    }

    static func success<T: Encodable>(_ data: T) throws -> NativeResponse {
        var body = Data(#"{"status":"success","data":"#.utf8)
        body.append(try JSONEncoder().encode(data))
        body.append(Data("}".utf8))
        return NativeResponse(status: 200, body: body)
    }

    static func json(_ object: Any, status: Int = 200) throws -> NativeResponse {
        try NativeResponse(status: status, body: JSONSerialization.data(withJSONObject: object))
    }

    static func body(_ request: NativeRequest) throws -> Data {
        guard case .json(let data) = request.body else { throw JournalError.invalidOperation }
        return data
    }

    static func object(_ request: NativeRequest) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: body(request)) as? [String: Any])
    }

    static func event(_ n: Int64 = 1, begin: UUID = UUID(), media: NativeWatchMedia = movie,
                      terminal: ViewingTerminal = .heartbeat) -> ViewingEvent {
        ViewingEvent(media: media, beginID: begin, replayFromBeginning: true, generation: 42,
                     sequence: n, positionMS: n * 11_000, durationMS: 120_000, terminal: terminal)
    }

    static func dispatch(_ replay: JournalReplay, _ scope: WriteScope, _ now: Date = Date()) async throws -> JournalAttempt {
        guard case .dispatch(let attempt) = try await replay.next(in: scope, now: now) else {
            throw JournalError.invalidOperation
        }
        return attempt
    }
}
#endif
