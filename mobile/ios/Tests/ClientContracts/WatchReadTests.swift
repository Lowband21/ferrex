import Foundation
import XCTest
import FerrexConnectFfi

/// ferrex-client-core's watch reads through the generated Swift API: one item's
/// progress (including the server's null percentage for a zero duration), a
/// series' watch status window by window, and its next episode. The bodies are
/// the shapes the watch handlers write (client-core's fixtures hold the full
/// renderings).
final class WatchReadTests: XCTestCase {
    private let media = "00000000-0000-4000-8000-000000000401"

    private func progress(_ fields: String) -> Data {
        Data(#"{"status":"success","data":{"media_id":"\#(media)",\#(fields)}}"#.utf8)
    }

    /// A series with one season of `episodes` episodes, the first two watched and the third half watched.
    private func series(_ tmdb: Int, episodes: Int, reason: String = "resume_in_progress") -> Data {
        let states = (1...episodes).map { n -> String in
            let state = n <= 2 ? #"{"state":"completed"}"# : n == 3 ? #"{"state":"in_progress","progress":0.5}"# : #"{"state":"unwatched"}"#
            return #""\#(n)":\#(state)"#
        }
        let season = #"{"key":{"tmdb_series_id":\#(tmdb),"season_number":1},"total":\#(episodes),"watched":2,"#
            + #""in_progress":1,"is_completed":false,"episodes":{\#(states.joined(separator: ","))}}"#
        let next = #"{"key":{"tmdb_series_id":\#(tmdb),"season_number":1,"episode_number":3},"#
            + #""playable_media_id":"\#(media)","reason":"\#(reason)"}"#
        return Data((#"{"status":"success","data":{"tmdb_series_id":\#(tmdb),"total_episodes":\#(episodes),"watched":2,"#
            + #""in_progress":1,"seasons":{"1":\#(season)},"next_episode":\#(next)}}"#).utf8)
    }

    func testProgressDecodesAndTakesTheServersNullPercentage() throws {
        let started = try XCTUnwrap(decodeMediaProgress(requestedMediaId: media, status: 200, retryAfter: nil,
            body: progress(#""position":1800.0,"duration":7200.0,"percentage":25.0,"is_completed":false"#)))
        XCTAssertEqual(started, MediaProgress(positionSeconds: 1800, durationSeconds: 7200, percentage: 25, isCompleted: false))
        let unknown = try XCTUnwrap(decodeMediaProgress(requestedMediaId: media, status: 200, retryAfter: nil,
            body: progress(#""position":30.0,"duration":0.0,"percentage":null,"is_completed":false"#)))
        XCTAssertNil(unknown.percentage)
        XCTAssertNil(try decodeMediaProgress(requestedMediaId: media, status: 200, retryAfter: nil,
            body: Data(#"{"status":"success","data":null}"#.utf8)))
        do {
            _ = try decodeMediaProgress(requestedMediaId: "00000000-0000-4000-8000-000000000999", status: 200, retryAfter: nil,
                body: progress(#""position":1.0,"duration":2.0,"percentage":50.0,"is_completed":false"#))
            XCTFail("Another item's progress decoded")
        } catch ResponseError.Malformed {}
        do {
            _ = try decodeMediaProgress(requestedMediaId: media, status: 404, retryAfter: nil, body: Data("Media not found".utf8))
            XCTFail("A refused progress read decoded")
        } catch ResponseError.NotFound(let code) {
            XCTAssertNil(code)
        }
    }

    func testSeriesEpisodesCrossAtMost256AtATime() throws {
        let handle = try SeriesWatchHandle.decode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                                  body: series(95396, episodes: 300))
        let summary = handle.summary()
        XCTAssertEqual(summary.tmdbSeriesId, 95396)
        XCTAssertEqual(summary.episodeCount, 300)
        XCTAssertEqual(summary.seasonCount, 1)
        XCTAssertEqual(summary.nextEpisode, NextEpisodeHint(seasonNumber: 1, episodeNumber: 3, playableMediaId: media,
                                                            reason: .resumeInProgress))
        let first = handle.episodes(offset: 0, limit: .max)
        XCTAssertEqual(first.episodes.count, 256)
        XCTAssertTrue(first.hasMore)
        XCTAssertEqual(first.episodes[0].state, .completed)
        XCTAssertEqual(first.episodes[2], SeriesEpisodeWatch(seasonNumber: 1, episodeNumber: 3, state: .inProgress, progress: 0.5))
        let rest = handle.episodes(offset: 256, limit: .max)
        XCTAssertEqual(rest.episodes.count, 44)
        XCTAssertFalse(rest.hasMore)
        XCTAssertEqual(rest.episodes.last?.episodeNumber, 300)
        XCTAssertEqual(handle.seasons(offset: 0, limit: 10).seasons.first?.episodeCount, 300)
        // An unknown reason reads as unknown, as Android keeps the string.
        let newer = try SeriesWatchHandle.decode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                                 body: series(95396, episodes: 3, reason: "added_later"))
        XCTAssertEqual(newer.summary().nextEpisode?.reason, .unknown)
        do {
            _ = try SeriesWatchHandle.decode(requestedTmdbSeriesId: 1, status: 200, retryAfter: nil, body: series(95396, episodes: 3))
            XCTFail("Another series' status decoded")
        } catch ResponseError.Malformed {}
    }

    func testNextEpisodeAlone() throws {
        let body = Data((#"{"status":"success","data":{"key":{"tmdb_series_id":95396,"season_number":2,"episode_number":1},"#
            + #""playable_media_id":null,"reason":"first_unwatched"}}"#).utf8)
        let next = try XCTUnwrap(decodeNextEpisode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil, body: body))
        XCTAssertEqual(next, NextEpisodeHint(seasonNumber: 2, episodeNumber: 1, playableMediaId: nil, reason: .firstUnwatched))
        XCTAssertNil(try decodeNextEpisode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                           body: Data(#"{"status":"success","data":null}"#.utf8)))
    }
}
