import CryptoKit
import Foundation
import XCTest
import FerrexConnectFfi

/// ferrex-client-core's own fixture answers (`ClientCoreCorpus`, the bytes the
/// server's types render) through the generated Swift exports the client
/// links. The expected values are copied by hand from each fixture's
/// `.projection.txt` (those files are not embedded), and some fixtures are
/// checked only in the fields the tests below name.
final class ClientCoreCorpusTests: XCTestCase {
    private typealias Corpus = ClientCoreCorpus

    private let server = "00000000-0000-4000-8000-00000000005e"

    /// The refusal a decode threw, or nil when it decoded.
    private func refusal(_ decode: () throws -> Void) -> ResponseError? {
        do {
            try decode()
            return nil
        } catch let error as ResponseError {
            return error
        } catch {
            XCTFail("Not a ResponseError: \(error)")
            return nil
        }
    }

    func testEmbeddedBytesAreTheFixtureFiles() {
        XCTAssertEqual(Corpus.all.count, 49)
        XCTAssertEqual(Set(Corpus.all.map(\.path)).count, Corpus.all.count)
        for answer in Corpus.all {
            let digest = SHA256.hash(data: answer.body).map { String(format: "%02x", $0) }.joined()
            XCTAssertEqual(digest, answer.sha256, answer.path)
        }
    }

    func testCapabilitiesChooseTheReadsTheirProjectionsPin() throws {
        func decoded(_ answer: ClientCoreCorpus.Answer) throws -> HomeCapabilities {
            try decodeHomeCapabilities(status: UInt16(answer.status), retryAfter: answer.retryAfter, body: answer.body)
        }
        let legacy = HomeRead(path: "/api/v1/home?include_hidden=true&limit=20", sourcesVersion: 1,
                              channelResumeVersion: nil, itemLimit: 20)
        let aware = try decoded(Corpus.homeCapabilitiesSourceAware)
        XCTAssertEqual(aware.serverId, server)
        XCTAssertEqual(aware.read, HomeRead(
            path: "/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1",
            sourcesVersion: 2, channelResumeVersion: 1, itemLimit: 20))
        XCTAssertEqual(try decoded(Corpus.homeCapabilitiesLegacyHome).read, legacy)
        XCTAssertEqual(try decoded(Corpus.homeCapabilitiesNewerRowSources).read, legacy)
        let none = try decoded(Corpus.homeCapabilitiesNoHome)
        XCTAssertEqual(none.serverId, server)
        XCTAssertNil(none.read)
    }

    func testHomeAnswersDecodeForTheReadTheyAnswer() throws {
        let aware = try XCTUnwrap(decodeHomeCapabilities(status: 200, retryAfter: nil,
                                                         body: Corpus.homeCapabilitiesSourceAware.body).read)
        let legacy = try XCTUnwrap(decodeHomeCapabilities(status: 200, retryAfter: nil,
                                                          body: Corpus.homeCapabilitiesLegacyHome.body).read)
        let every = try HomeHandle.decode(read: aware, status: 200, retryAfter: nil, body: Corpus.homeSourcesEveryRow.body)
        let summary = every.summary()
        XCTAssertEqual(summary.schemaVersion, 2)
        XCTAssertEqual(summary.serverId, server)
        XCTAssertEqual([summary.policyRevision, summary.corpusRevision], [7, 11])
        XCTAssertEqual([summary.rowCount, summary.itemCount, summary.resumeChannelCount], [6, 6, 1])
        let rows = every.rows(offset: 0, limit: .max)
        XCTAssertFalse(rows.hasMore)
        XCTAssertEqual(rows.rows.map(\.rowKey), ["continue_watching", "channels", "recently_added",
                                                 "collection_000000000000400080000000000000c0", "unwatched_series",
                                                 "top_rated"])
        XCTAssertEqual(rows.rows.map(\.status), [.ready, .ready, .ready, .ready, .hidden, .unavailable])
        let arrival = try XCTUnwrap(rows.rows.first?.items.first)
        XCTAssertEqual(arrival.title, "Arrival")
        XCTAssertEqual(arrival.mediaKind, .movie)
        XCTAssertEqual(arrival.watch?.status, .inProgress)
        XCTAssertEqual(arrival.playback?.hint, .resume)
        let severance = try XCTUnwrap(rows.rows.first?.items.last)
        XCTAssertEqual(severance.mediaKind, .series)
        XCTAssertEqual(severance.playback?.targetMediaKind, .episode)
        XCTAssertEqual(severance.playback?.targetMediaId, "00000000-0000-4000-8000-000000000401")

        let placements = every.channelPlacements(offset: 0, limit: .max)
        XCTAssertEqual(placements.count, 3)
        let between = try XCTUnwrap(placements.first)
        XCTAssertEqual(between.channelId, every.channelIds(list: .resume, offset: 0, limit: 1).channelIds.first)
        XCTAssertEqual(between.continueIndex, 1)
        XCTAssertTrue(between.hasPosition)
        XCTAssertEqual(between.progress, 0.25)
        XCTAssertEqual(between.backdrop?.category, .backdrop)
        XCTAssertEqual(between.backdrop?.width, 9000)
        let shelf = try XCTUnwrap(every.channelPlacements(offset: 1, limit: 1).first)
        XCTAssertTrue(shelf.personal)
        XCTAssertNil(shelf.continueIndex)
        XCTAssertNotNil(shelf.poster)
        XCTAssertNil(shelf.poster?.category)

        let saved = try HomeHandle.decode(read: aware, status: 200, retryAfter: nil,
                                          body: Corpus.homeSourcesNoChannelsSaved.body)
        XCTAssertEqual([saved.summary().rowCount, saved.summary().itemCount], [2, 2])
        let old = try HomeHandle.decode(read: legacy, status: 200, retryAfter: nil, body: Corpus.homeLegacy.body)
        XCTAssertEqual([old.summary().schemaVersion, old.summary().rowCount, old.summary().itemCount], [1, 4, 6])
        let unconfigured = try HomeHandle.decode(read: legacy, status: 200, retryAfter: nil,
                                                 body: Corpus.homeLegacyUnconfiguredCatalog.body)
        XCTAssertEqual(unconfigured.summary().catalogStatus, .unconfigured)
        // An answer is decoded against the read it answers: schema 2 does not answer the legacy read.
        guard case .Malformed? = refusal({ _ = try HomeHandle.decode(read: legacy, status: 200, retryAfter: nil,
                                                                      body: Corpus.homeSourcesEveryRow.body) }) else {
            return XCTFail("A source-aware Home answered the legacy read")
        }
    }

    func testTheIndexAnswersProjectAsPinned() throws {
        let all = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: Corpus.catalogIndexAllLibraries.body)
        let summary = all.summary()
        XCTAssertEqual(summary.requestId, "00000000-0000-4000-8000-00000000beef")
        XCTAssertEqual(summary.stamp, CatalogIndexStamp(
            accountId: "00000000-0000-4000-8000-000000000acc", serverId: server, policyRevision: 7, corpusRevision: 11,
            catalogSequence: 42, watchSequence: 9))
        XCTAssertEqual(summary.total, 3)
        XCTAssertEqual(summary.movies, CatalogIndexCount(total: 2, matched: 2))
        XCTAssertEqual(summary.series, CatalogIndexCount(total: 1, matched: 1))
        let window = all.window(offset: 0, limit: 256)
        XCTAssertFalse(window.hasMore)
        XCTAssertEqual(window.items, [
            CatalogIndexItem(mediaId: "00000000-0000-4000-8000-000000000101", kind: .movie,
                             libraryId: "00000000-0000-4000-8000-0000000000a1"),
            CatalogIndexItem(mediaId: "00000000-0000-4000-8000-000000000201", kind: .series,
                             libraryId: "00000000-0000-4000-8000-0000000000a2"),
            CatalogIndexItem(mediaId: "00000000-0000-4000-8000-000000000102", kind: .movie,
                             libraryId: "00000000-0000-4000-8000-0000000000a1"),
        ])
        let none = try CatalogIndexHandle.decode(status: 200, retryAfter: nil, body: Corpus.catalogIndexNoReadableLibrary.body)
        XCTAssertEqual(none.summary().total, 0)
        XCTAssertEqual(none.summary().requestId, "00000000-0000-4000-8000-00000000bef0")
    }

    func testTheServersRefusalsClassifyAsPinned() {
        func classified(_ answer: ClientCoreCorpus.Answer, retryAfter: String?? = .none) -> ResponseError? {
            refusal { _ = try CatalogIndexHandle.decode(status: UInt16(answer.status), retryAfter: retryAfter ?? answer.retryAfter,
                                                         body: answer.body) }
        }
        guard case .Preparing(let seconds)? = classified(Corpus.errorCatalogIndexPreparing) else {
            return XCTFail("The server's preparing answer is Preparing")
        }
        XCTAssertEqual(seconds, 1)
        // The same body without the server's Retry-After is not its preparing answer.
        guard case .Conflict(let none)? = classified(Corpus.errorCatalogIndexPreparing, retryAfter: .some(nil)) else {
            return XCTFail("A near miss is a Conflict")
        }
        XCTAssertNil(none)
        guard case .Conflict(let token)? = classified(Corpus.errorReasonToken) else { return XCTFail("A 409 is a Conflict") }
        XCTAssertEqual(token, "index_changed")
        guard case .NotFound(let prose)? = classified(Corpus.errorReasonProse) else { return XCTFail("A 404 is NotFound") }
        XCTAssertNil(prose, "Prose never becomes a code")
    }

    func testWatchReadsProjectAsPinned() throws {
        let media = "00000000-0000-4000-8000-000000000401"
        func progress(_ answer: ClientCoreCorpus.Answer) throws -> MediaProgress? {
            try decodeMediaProgress(requestedMediaId: media, status: UInt16(answer.status), retryAfter: answer.retryAfter,
                                    body: answer.body)
        }
        XCTAssertEqual(try progress(Corpus.mediaProgressInProgress),
                       MediaProgress(positionSeconds: 1800, durationSeconds: 7200, percentage: 25, isCompleted: false))
        XCTAssertEqual(try progress(Corpus.mediaProgressCompletedWithoutProgress),
                       MediaProgress(positionSeconds: 0, durationSeconds: 0, percentage: 100, isCompleted: true))
        XCTAssertEqual(try progress(Corpus.mediaProgressUnknownDuration),
                       MediaProgress(positionSeconds: 30, durationSeconds: 0, percentage: nil, isCompleted: false))
        XCTAssertNil(try progress(Corpus.mediaProgressNone))
        // The answer names the item asked for: another item's request refuses it.
        guard case .Malformed? = refusal({
            _ = try decodeMediaProgress(requestedMediaId: "00000000-0000-4000-8000-000000000403", status: 200,
                                        retryAfter: nil, body: Corpus.mediaProgressInProgress.body)
        }) else { return XCTFail("Another item's progress decoded") }

        let resume = NextEpisodeHint(seasonNumber: 1, episodeNumber: 3,
                                     playableMediaId: "00000000-0000-4000-8000-000000000403", reason: .resumeInProgress)
        let started = try SeriesWatchHandle.decode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                                   body: Corpus.seriesWatchStarted.body)
        XCTAssertEqual(started.summary(), SeriesWatchSummary(tmdbSeriesId: 95396, totalEpisodes: 19, watched: 2,
                                                             inProgress: 1, nextEpisode: resume, seasonCount: 2,
                                                             episodeCount: 5))
        XCTAssertEqual(started.seasons(offset: 0, limit: .max).seasons, [
            SeriesSeasonWatch(seasonNumber: 1, total: 9, watched: 2, inProgress: 1, isCompleted: false, episodeCount: 4),
            SeriesSeasonWatch(seasonNumber: 2, total: 10, watched: 0, inProgress: 0, isCompleted: false, episodeCount: 1),
        ])
        XCTAssertEqual(started.episodes(offset: 0, limit: .max).episodes, [
            SeriesEpisodeWatch(seasonNumber: 1, episodeNumber: 1, state: .completed, progress: 1),
            SeriesEpisodeWatch(seasonNumber: 1, episodeNumber: 2, state: .completed, progress: 1),
            SeriesEpisodeWatch(seasonNumber: 1, episodeNumber: 3, state: .inProgress, progress: 0.4),
            SeriesEpisodeWatch(seasonNumber: 1, episodeNumber: 4, state: .unwatched, progress: 0),
            SeriesEpisodeWatch(seasonNumber: 2, episodeNumber: 1, state: .unwatched, progress: 0),
        ])
        let finished = try SeriesWatchHandle.decode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                                    body: Corpus.seriesWatchFinished.body)
        XCTAssertNil(finished.summary().nextEpisode)
        XCTAssertEqual(finished.seasons(offset: 0, limit: .max).seasons.first?.isCompleted, true)

        XCTAssertEqual(try decodeNextEpisode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                             body: Corpus.nextEpisodeResume.body), resume)
        XCTAssertNil(try decodeNextEpisode(requestedTmdbSeriesId: 95396, status: 200, retryAfter: nil,
                                           body: Corpus.nextEpisodeNone.body))
    }
}
