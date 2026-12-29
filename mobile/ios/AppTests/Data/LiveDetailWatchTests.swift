import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Detail pages' watch state over the session's seam: client-core's fixture
/// answers for an item's progress and a series' watch status, through the
/// real FerrexConnectFfi export, mapped to the page's own episodes by season
/// and episode number. Fixtures without a verified writer stay read-only.
final class LiveDetailWatchTests: XCTestCase {
    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    /// The watch fixtures' item (`media_progress/*`): S1E3 of the series below.
    private var item: String { id(0x401) }
    private let tmdb: Int64 = 95_396

    private var series: DetailSeries { DetailSeries(id: id(0x201), title: "Severance", tmdbID: tmdb) }

    /// `CorpusDataFixture.severance`'s episodes as detail records.
    @MainActor
    private var episodes: [DetailEpisode] {
        CorpusDataFixture.severance.episodes.map {
            DetailEpisode(id: $0.id, series: id(0x201), seasonNumber: UInt32($0.seasonNumber),
                          episodeNumber: UInt32($0.number), title: $0.name ?? "")
        }
    }

    @MainActor
    private func fixture() async -> (CorpusDataFixture, LiveDetailWatch) {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        return (fixture, LiveDetailWatch(data: fixture.data))
    }

    private func readOnly(availability: DetailWatchAvailability = .ready, progress: [MediaKey: DetailProgress] = [:],
                          series: DetailSeriesWatch? = nil) -> DetailWatchSnapshot {
        DetailWatchSnapshot(availability: availability, progress: progress, series: series, manual: false, clear: false,
                            bulk: false)
    }

    /// A movie's progress in each of the shapes the server writes.
    @MainActor
    func testAMoviesProgressIsReadForItsLogicalID() async throws {
        let (fixture, watch) = await fixture()
        let movie = DetailRecord.movie(DetailMovie(id: item.uppercased(), title: "Arrival"))
        let path = LiveDetailWatch.progressPath(item)
        let cases: [(ClientCoreCorpus.Answer, DetailProgress?)] = [
            (ClientCoreCorpus.mediaProgressInProgress, DetailProgress(positionSeconds: 1800, durationSeconds: 7200)),
            (ClientCoreCorpus.mediaProgressCompletedWithoutProgress,
             DetailProgress(positionSeconds: 0, durationSeconds: 0, completed: true)),
            (ClientCoreCorpus.mediaProgressUnknownDuration, DetailProgress(positionSeconds: 30, durationSeconds: 0)),
            (ClientCoreCorpus.mediaProgressNone, nil),
        ]
        for (answer, expected) in cases {
            fixture.json.answer(path, corpus: answer)
            let snapshot = await watch.snapshot(for: movie)
            XCTAssertEqual(snapshot, readOnly(progress: expected.map { [item: $0] } ?? [:]), answer.path)
        }
        XCTAssertEqual(fixture.json.paths(), Array(repeating: path, count: 4))
        XCTAssertEqual(fixture.json.requests.last?.evidence, [.reachability, .accessRefusal])

        fixture.json.answer(path, NativeResponse(status: 404, body: Data("Media not found".utf8)))
        let refused = await watch.snapshot(for: movie)
        XCTAssertEqual(refused, readOnly(availability: .unavailable(message: "The server does not have this.")))
    }

    /// A series page: the status's counts, seasons and episode states keyed by
    /// the page's episodes, its next episode by number (the fixture's playable
    /// file id `…403` is never read as an item), and the resuming episode's
    /// progress.
    @MainActor
    func testASeriesPageReadsTheStatusAndTheResumingEpisodesProgress() async throws {
        let (fixture, watch) = await fixture()
        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), corpus: ClientCoreCorpus.seriesWatchStarted)
        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        let record = DetailRecord.series(series, seasons: [], episodes: .available(episodes))
        let snapshot = await watch.snapshot(for: record)
        let expected = DetailSeriesWatch(
            counts: DetailWatchCounts(watched: 2, total: 19, inProgress: 1, completed: false),
            seasons: [1: DetailWatchCounts(watched: 2, total: 9, inProgress: 1, completed: false),
                      2: DetailWatchCounts(watched: 0, total: 10, inProgress: 0, completed: false)],
            episodes: [id(0x411): .completed, id(0x412): .completed, item: .inProgress, id(0x414): .unwatched,
                       id(0x421): .unwatched],
            nextUp: DetailNextUp(episode: item, seasonNumber: 1, episodeNumber: 3, resumes: true))
        XCTAssertEqual(snapshot, readOnly(progress: [item: DetailProgress(positionSeconds: 1800, durationSeconds: 7200)],
                                          series: expected))
        XCTAssertEqual(fixture.json.paths(), [LiveDetailWatch.seriesPath(95_396), LiveDetailWatch.progressPath(item)])
        XCTAssertFalse(fixture.json.paths().contains(LiveDetailWatch.progressPath(id(0x403))))

        // A finished series: complete counts, no next episode, nothing to resume.
        let finished = CorpusDataFixture()
        await finished.ready()
        finished.json.answer(LiveDetailWatch.seriesPath(95_396), corpus: ClientCoreCorpus.seriesWatchFinished)
        let done = await LiveDetailWatch(data: finished.data).snapshot(for: record)
        XCTAssertEqual(done.series?.counts, DetailWatchCounts(watched: 2, total: 2, inProgress: 0, completed: true))
        XCTAssertNil(done.series?.nextUp)
        XCTAssertEqual(done.series?.episodes, [id(0x411): .completed, id(0x412): .completed])
        XCTAssertEqual(finished.json.paths(), [LiveDetailWatch.seriesPath(95_396)])
    }

    /// Season and episode pages read the same status for their own episodes;
    /// an episode's progress is read once.
    @MainActor
    func testSeasonAndEpisodePagesReadTheStatusForTheirEpisodes() async throws {
        let (fixture, watch) = await fixture()
        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), corpus: ClientCoreCorpus.seriesWatchStarted)
        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        let seasonOne = episodes.filter { $0.seasonNumber == 1 }
        let season = await watch.snapshot(for: .season(DetailSeason(id: id(0x301), number: 1, title: "Season 1"),
                                                        series: series, episodes: seasonOne))
        XCTAssertEqual(season.availability, .ready)
        XCTAssertEqual(season.series?.seasons[1], DetailWatchCounts(watched: 2, total: 9, inProgress: 1, completed: false))
        XCTAssertEqual(season.series?.episodes.count, 4, "Season 2's episode is not on this page")
        XCTAssertEqual(season.progress[item], DetailProgress(positionSeconds: 1800, durationSeconds: 7200))

        let third = try XCTUnwrap(seasonOne.first { $0.episodeNumber == 3 })
        let before = fixture.json.requests.count
        let episode = await watch.snapshot(for: .episode(third, series: series,
                                                          siblings: seasonOne.filter { $0.episodeNumber != 3 }))
        XCTAssertEqual(episode.series?.episodes[item], .inProgress)
        XCTAssertEqual(episode.progress[item], DetailProgress(positionSeconds: 1800, durationSeconds: 7200))
        XCTAssertEqual(Array(fixture.json.paths().suffix(from: before)),
                       [LiveDetailWatch.seriesPath(95_396), LiveDetailWatch.progressPath(item)])
    }

    /// A status that cannot be read leaves the page without series state and
    /// says why. A local show uses its own library identity.
    @MainActor
    func testAFailedStatusIsUnavailableAndALocalShowUsesItsCopyID() async throws {
        let (fixture, watch) = await fixture()
        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), NativeResponse(status: 500, body: Data("boom".utf8)))
        let record = DetailRecord.series(series, seasons: [], episodes: .available(episodes))
        let failed = await watch.snapshot(for: record)
        XCTAssertEqual(failed, readOnly(availability: .unavailable(message: "The server failed (HTTP 500). Retry.")))
        XCTAssertEqual(fixture.json.paths(), [LiveDetailWatch.seriesPath(95_396)])

        let untracked = DetailRecord.series(DetailSeries(id: id(0x201), title: "Severance"), seasons: [],
                                            episodes: .available(episodes))
        let copy = id(0x201).lowercased()
        let path = "api/v1/watch/series/" + copy
        let response = """
        {"status":"success","data":{"series_id":"\(copy)","tmdb_series_id":0,"total_episodes":2,"watched":1,
        "in_progress":0,"seasons":{},"next_episode":null}}
        """
        fixture.json.answer(path, NativeResponse(status: 200, body: Data(response.utf8)))
        let local = await watch.snapshot(for: untracked)
        let counts = DetailWatchCounts(watched: 1, total: 2, inProgress: 0, completed: false)
        XCTAssertEqual(local, readOnly(series: DetailSeriesWatch(counts: counts)))
        XCTAssertEqual(fixture.json.paths(), [LiveDetailWatch.seriesPath(95_396), path])

        let otherCopy = response.replacingOccurrences(of: copy, with: id(0x202).lowercased())
        fixture.json.answer(path, NativeResponse(status: 200, body: Data(otherCopy.utf8)))
        let unrelated = await watch.snapshot(for: untracked)
        XCTAssertNil(unrelated.series)
        guard case .unavailable = unrelated.availability else { return XCTFail("Accepted another copy’s watch status") }
    }

    /// An episode page reads its own progress whatever the series' status
    /// answers (Android's episode page never reads the status): without the
    /// status it has no series state, and its own progress, or that it has
    /// none, is still known. Its own read failing is what makes it unavailable.
    @MainActor
    func testAnEpisodePageReadsItsOwnProgressWithoutTheStatus() async throws {
        let (fixture, watch) = await fixture()
        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), NativeResponse(status: 500, body: Data("boom".utf8)))
        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        let seasonOne = episodes.filter { $0.seasonNumber == 1 }
        let third = try XCTUnwrap(seasonOne.first { $0.episodeNumber == 3 })
        let record = DetailRecord.episode(third, series: series, siblings: seasonOne.filter { $0.episodeNumber != 3 })
        let resuming = await watch.snapshot(for: record)
        XCTAssertEqual(resuming, readOnly(progress: [item: DetailProgress(positionSeconds: 1800, durationSeconds: 7200)]))
        XCTAssertEqual(fixture.json.paths(), [LiveDetailWatch.seriesPath(95_396), LiveDetailWatch.progressPath(item)])

        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressNone)
        let none = await watch.snapshot(for: record)
        XCTAssertEqual(none, readOnly(), "Ready: the episode has no progress")

        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), corpus: ClientCoreCorpus.seriesWatchStarted)
        fixture.json.answer(LiveDetailWatch.progressPath(item), NativeResponse(status: 503))
        let refused = await watch.snapshot(for: record)
        XCTAssertEqual(refused.availability, .unavailable(message: "The server is busy. Retry shortly."))
        XCTAssertEqual(refused.series?.episodes[item], .inProgress)
        XCTAssertTrue(refused.progress.isEmpty)
    }

    /// A season page without the series' status (a local or remote status that
    /// cannot be read) reads each of its episodes' progress, four at a time
    /// (five episodes here: two chunks), so a ready snapshot has read every
    /// episode on the page.
    @MainActor
    func testASeasonPageWithoutTheStatusReadsEachOfItsEpisodes() async throws {
        let (fixture, watch) = await fixture()
        let page = episodes
        for other in page.map(\.id) where other != item {
            fixture.json.answer(LiveDetailWatch.progressPath(other), corpus: ClientCoreCorpus.mediaProgressNone)
        }
        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        let season = DetailSeason(id: id(0x301), number: 1, title: "Season 1")
        let progress = [item: DetailProgress(positionSeconds: 1800, durationSeconds: 7200)]
        let everyEpisode = Set(page.map { LiveDetailWatch.progressPath($0.id) })
        XCTAssertEqual(everyEpisode.count, 5)

        let untracked = DetailSeries(id: id(0x201), title: "Severance")
        let localPath = "api/v1/watch/series/" + untracked.id.lowercased()
        fixture.json.answer(localPath, NativeResponse(status: 404, body: Data()))
        let unknown = await watch.snapshot(for: .season(season, series: untracked, episodes: page))
        XCTAssertEqual(unknown, readOnly(progress: progress))
        XCTAssertEqual(fixture.json.requests.count, 6)
        XCTAssertEqual(fixture.json.paths().first, localPath)
        XCTAssertEqual(Set(fixture.json.paths().dropFirst()), everyEpisode)
        XCTAssertEqual(fixture.json.paths().last, LiveDetailWatch.progressPath(id(0x421)), "Season 2's episode is the second chunk")

        fixture.json.answer(LiveDetailWatch.seriesPath(95_396), NativeResponse(status: 500, body: Data("boom".utf8)))
        let before = fixture.json.requests.count
        let failed = await watch.snapshot(for: .season(season, series: series, episodes: page))
        XCTAssertEqual(failed, readOnly(progress: progress))
        let reads = Array(fixture.json.paths().suffix(from: before))
        XCTAssertEqual(reads.count, 6)
        XCTAssertEqual(reads.first, LiveDetailWatch.seriesPath(95_396))
        XCTAssertEqual(Set(reads.dropFirst()), everyEpisode)
    }

    @MainActor
    func testHeldWatchReadCannotRestoreProgressAfterCacheOrGrantReplacement() async throws {
        for replaceCache in [true, false] {
            let (fixture, watch) = await fixture()
            let identity = CorpusSession.identity()
            let path = LiveDetailWatch.progressPath(item)
            let movie = DetailRecord.movie(DetailMovie(id: item, title: "Arrival"))
            fixture.json.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress, ClientCoreCorpus.mediaProgressNone)
            fixture.json.held = [path]
            let pending = Task { await watch.snapshot(for: movie) }
            await fixture.json.waitForHeldRequest()
            XCTAssertEqual(fixture.json.waitingCount, 1)

            if replaceCache {
                fixture.data.clearCaches(server: identity.server, account: identity.account)
            } else {
                fixture.data.follow(.failed(.accessRejected(server: identity.server, refusal: .forbidden)))
                fixture.data.follow(.ready(identity))
            }
            await fixture.data.librariesReady()
            fixture.json.release()
            let stale = await pending.value
            guard case .unavailable = stale.availability else { return XCTFail("Published retired progress") }
            XCTAssertTrue(stale.progress.isEmpty)
            XCTAssertNil(stale.reviewed)
            let fresh = await watch.snapshot(for: movie)
            XCTAssertEqual(fresh, readOnly())
            XCTAssertEqual(fixture.json.paths().filter { $0 == path }, [path, path])
        }
    }

    @MainActor
    func testDirectoryRefusalBlocksWatchReadsAndRetiresHeldProgressEvenAfterRecovery() async throws {
        let (fixture, watch) = await fixture()
        let scope = try XCTUnwrap(fixture.data.scope)
        let movie = DetailRecord.movie(DetailMovie(id: item, title: "Arrival"))
        let path = LiveDetailWatch.progressPath(item)
        let list = "api/v1/libraries"
        fixture.json.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress, ClientCoreCorpus.mediaProgressNone)
        fixture.json.held = [path]
        let pending = Task { await watch.snapshot(for: movie) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)

        fixture.library.statuses[list] = 403
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        let refused = await watch.snapshot(for: movie)
        guard case .unavailable = refused.availability else {
            fixture.json.release()
            return XCTFail("Read through a refusal")
        }
        XCTAssertEqual(fixture.json.paths(), [path])

        fixture.library.statuses[list] = nil
        await fixture.data.repository.refreshLibraries(scope, syncSelected: false)
        fixture.json.release()
        let late = await pending.value
        guard case .unavailable = late.availability else { return XCTFail("Reused progress after a refusal") }
        XCTAssertTrue(late.progress.isEmpty)
        XCTAssertNil(late.reviewed)
        let fresh = await watch.snapshot(for: movie)
        XCTAssertEqual(fresh, readOnly())
        XCTAssertEqual(fixture.json.paths(), [path, path])
    }

    @MainActor
    func testDelayedProgressCannotSupplyANewLoginOrAWithdrawnGrantWithAnAction() async throws {
        let original = CorpusSession.identity()
        func replacement(deviceSession: UUID, generation: UUID?, scope: NativeSessionScope) -> NativeSessionIdentity {
            NativeSessionIdentity(authority: original.authority, access: original.access,
                                  deviceID: original.deviceID, deviceSessionID: deviceSession,
                                  loginGeneration: generation, scope: scope)
        }
        let changes: [NativeSessionIdentity?] = [
            nil,
            replacement(deviceSession: UUID(), generation: original.loginGeneration, scope: .full),
            replacement(deviceSession: original.deviceSessionID, generation: UUID(), scope: .full),
            replacement(deviceSession: original.deviceSessionID, generation: original.loginGeneration, scope: .playback)
        ]
        for login in changes {
            let (fixture, watch) = await fixture()
            let path = LiveDetailWatch.progressPath(item)
            fixture.json.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
            fixture.json.held = [path]
            let record = DetailRecord.movie(DetailMovie(id: item, title: "Arrival"))
            let pending = Task { await watch.snapshot(for: record) }
            await fixture.json.waitForHeldRequest()
            XCTAssertEqual(fixture.json.waitingCount, 1)
            if let login {
                fixture.data.follow(.ready(login))
            } else {
                fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
            }
            XCTAssertEqual(fixture.data.scope, LibraryScope(login ?? original))
            fixture.json.held = []
            fixture.json.release()
            let after = await pending.value
            guard case .unavailable = after.availability else { return XCTFail("Accepted an old answer") }
            XCTAssertTrue(after.progress.isEmpty)
            XCTAssertNil(after.reviewed)
            XCTAssertFalse(after.manual || after.clear)
            XCTAssertEqual(fixture.json.paths(), [path])
        }
    }

    /// A command without a reviewed target reads the state again and sends
    /// no write, and nothing is read for a signed-out session.
    @MainActor
    func testCommandsWriteNothingAndSignedOutReadsNothing() async throws {
        let (fixture, watch) = await fixture()
        fixture.json.answer(LiveDetailWatch.progressPath(item), corpus: ClientCoreCorpus.mediaProgressInProgress)
        let movie = DetailRecord.movie(DetailMovie(id: item, title: "Arrival"))
        let after = await watch.perform(.markWatched, on: .media(item, kind: .movie), for: movie)
        XCTAssertEqual(after.progress[item], DetailProgress(positionSeconds: 1800, durationSeconds: 7200))
        XCTAssertFalse(after.manual || after.clear || after.bulk)
        XCTAssertEqual(fixture.json.requests.map(\.method), [.get])

        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        let signedOut = await watch.snapshot(for: movie)
        XCTAssertEqual(signedOut, readOnly(availability: .unavailable(message: "Sign in to read watch state.")))
        XCTAssertEqual(fixture.json.requests.count, 1)
    }
}
