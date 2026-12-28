import Foundation
import UIKit
import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient
@testable import FerrexFoundation

@MainActor
private final class PlaceServer {
    var enrolled = false
    var anchor: StoryPlace?
    var supported = true
    var current = true
    var stale = false
    var missing = false
    var pausedStill: UInt64?
    var pending: CheckedContinuation<Void, Never>?
    private(set) var limits = [UUID: Int]()
    private(set) var stills = [StoryPlace]()
    private(set) var verified = [StoryPlace]()
    private(set) var anchors = 0
    private lazy var image = UIGraphicsImageRenderer(size: CGSize(width: 8, height: 4))
        .jpegData(withCompressionQuality: 0.8) { context in
            UIColor.blue.setFill()
            context.fill(CGRect(x: 0, y: 0, width: 8, height: 4))
        }

    func access(_ shown: DetailShownActions) throws -> PlaceAccess {
        guard let primary = shown.layout.primary, case .play(let subject, _, false) = primary.effect,
              let target = shown.targets[subject], let file = UUID(uuidString: target.subject.file.id)
        else { throw NativeRequestError.invalidPath }
        let source = StorySource(file_id: file, revision: "grant", enabled: enrolled, can_manage: false,
                                 file_revision: "cut", tools: supported)
        let connection = StoryConnection(canManage: false, requireCurrent: {
            if !self.current { throw NativeRequestError.stale }
        }, send: send)
        return PlaceAccess(source: source, connection: connection)
    }

    func open(_ model: DetailPageModel) async throws -> PlaceFinder {
        let shown = try XCTUnwrap(model.storyActions)
        let finder = try XCTUnwrap(model.findMyPlace(in: shown, access: try access(shown)))
        finder.open()
        try await playerEventually { finder.frame != nil && !finder.loading }
        return finder
    }

    private func send(_ request: NativeRequest) async throws -> NativeResponse {
        let payload: String
        if request.path.hasPrefix("api/v1/story/anchor/") {
            anchors += 1
            XCTAssertTrue(enrolled)
            XCTAssertEqual(request.method, .get)
            let value = try JSONEncoder().encode(anchor)
            payload = #"{"anchor":\#(String(decoding: value, as: UTF8.self))}"#
        } else {
            XCTAssertEqual(request.method, .post)
            XCTAssertFalse(request.replayAfterRefresh)
            guard case .json(let body) = request.body else { throw NativeRequestError.undecodable }
            switch request.path {
            case "api/v1/story/places":
                guard let json = try JSONSerialization.jsonObject(with: body) as? [String: Any],
                      let key = json["file_id"] as? String, let file = UUID(uuidString: key)
                else { throw NativeRequestError.undecodable }
                let limit = json["limit_ms"] as? Int
                limits[file] = limit ?? -1
                let starts = [0, 455_000, 1_351_000, 1_507_000].filter { $0 + 2_000 < (limit ?? 2_400_000) }
                let marks = starts.map { start in
                    #"{"start_ms":\#(start),"still_ms":\#(start + 2000),"kind":"dialogue"}"#
                }.joined(separator: ",")
                payload = #"{"file_id":"\#(file)","file_revision":"cut","duration_ms":2400000,"marks":[\#(marks)]}"#
            case "api/v1/story/still":
                XCTAssertEqual(request.maximumResponseBytes, 512 * 1024)
                let point = try JSONDecoder().decode(StoryPlace.self, from: body)
                stills.append(point)
                if missing { return NativeResponse(status: 404) }
                if point.position_ms == pausedStill { await withCheckedContinuation { pending = $0 } }
                return NativeResponse(status: 200, headers: ["Content-Type": "image/jpeg"], body: image)
            case "api/v1/story/recover":
                let point = try JSONDecoder().decode(StoryPlace.self, from: body)
                verified.append(point)
                let reply = StoryPlace(file_id: point.file_id, file_revision: stale ? "other" : point.file_revision,
                                       position_ms: point.position_ms)
                payload = String(decoding: try JSONEncoder().encode(reply), as: UTF8.self)
            default:
                XCTFail("Looking for a place must not access history, captions, settings or progress")
                throw NativeRequestError.invalidPath
            }
        }
        return NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(payload)}"#.utf8))
    }
}

@MainActor
final class PlaceFinderTests: XCTestCase {
    private typealias F = DetailFixtures

    func testAutoplayLookbackConfirmsOneMomentEarlierAndPreservesOriginalResume() async throws {
        var watch = F.seriesWatch
        watch.progress[F.episodeKey(1, 3)] = DetailProgress(positionSeconds: 1_160, durationSeconds: 2_400)
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: watch)
        let model = harness.model(F.seriesItem)
        await model.load()
        let server = PlaceServer()
        let finder = try await server.open(model)
        defer { finder.close() }
        XCTAssertEqual(finder.search.entries.map(\.number), ["S1 E1", "S1 E2", "S1 E3"])
        XCTAssertEqual(finder.originalPlace?.label, "S1 E3 · 19:20")
        XCTAssertEqual(finder.frame?.cursor.entry, 1)
        XCTAssertEqual(finder.frame?.cursor.pass, .moments)
        XCTAssertEqual(server.anchors, 0)
        for index in 1...3 {
            finder.step()
            finder.step() // A tap during a fetch must not skip an unseen picture.
            try await playerEventually { finder.frame?.cursor.mark == index }
        }
        XCTAssertNil(finder.next)
        XCTAssertTrue(finder.nextEpisode)
        finder.startScanning()
        XCTAssertFalse(finder.scanning)
        XCTAssertEqual(finder.frame?.mark.start_ms, 1_507_000)
        finder.unfamiliar()
        try await playerEventually { finder.frame?.cursor.pass == .confirm }
        XCTAssertTrue(finder.backedUp)
        XCTAssertEqual(finder.frame?.mark.start_ms, 1_351_000)
        XCTAssertTrue(server.verified.isEmpty)
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertFalse(model.playFromPlace(finder))

        finder.select()
        finder.select()
        try await playerEventually { finder.confirmed != nil }
        XCTAssertEqual(server.verified.count, 1)
        XCTAssertEqual(server.verified.first?.position_ms, 1_351_000)
        XCTAssertEqual(server.verified.first?.file_id, UUID(uuidString: F.episodeFileKey(1, 2)))
        XCTAssertEqual(server.stills.map(\.position_ms), [2_000, 457_000, 1_353_000, 1_509_000])
        XCTAssertTrue(model.playFromPlace(finder))
        let request = try XCTUnwrap(harness.playback.requests.first)
        XCTAssertEqual(request.subject.media, F.episodeKey(1, 2))
        XCTAssertEqual(request.start, .at(seconds: 1_351))
        XCTAssertFalse(request.catchUp)
        XCTAssertEqual(request.originalPlace?.target.subject.media, F.episodeKey(1, 3))
        XCTAssertEqual(request.originalPlace?.positionMS, 1_160_000)
        XCTAssertTrue(harness.watch.performed.isEmpty)
    }

    func testLateCompletionWithNoResumeDoesNotTrapTheEpisodeTourAtThePilot() async throws {
        let watch = DetailWatchSnapshot(
            availability: .ready, progress: [:],
            series: DetailSeriesWatch(
                counts: DetailWatchCounts(watched: 1, total: 5),
                seasons: [1: DetailWatchCounts(watched: 0, total: 3), 2: DetailWatchCounts(watched: 1, total: 2)],
                episodes: [F.episodeKey(2, 1): .completed],
                nextUp: DetailNextUp(episode: F.episodeKey(1, 1), seasonNumber: 1, episodeNumber: 1, resumes: false)))
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)], watch: watch)
        let model = harness.model(F.seriesItem)
        await model.load()
        let server = PlaceServer()
        let finder = try await server.open(model)
        defer { finder.close() }
        XCTAssertEqual(finder.frame?.cursor.pass, .episodes)
        XCTAssertEqual(finder.search.entries.count, 5)
        XCTAssertNil(finder.originalPlace)
        finder.step()
        try await playerEventually { finder.frame?.cursor.entry == 1 }
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(server.verified.isEmpty)
    }

    func testSeasonJumpsChooseOneOpeningAndNeverStartAScanOrPlayback() async throws {
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)])
        let model = harness.model(F.seriesItem)
        await model.load()
        let server = PlaceServer()
        let finder = try await server.open(model)
        defer { finder.close() }
        XCTAssertNil(finder.adjacentSeason(forward: false))
        finder.jumpSeason(forward: true)
        try await playerEventually { finder.frame?.places.file_id == UUID(uuidString: F.episodeFileKey(2, 1)) }
        XCTAssertEqual(finder.frame?.cursor.pass, .episodes)
        XCTAssertFalse(finder.scanning)
        XCTAssertNil(finder.adjacentSeason(forward: true))
        finder.jumpSeason(forward: false)
        try await playerEventually { finder.frame?.places.file_id == UUID(uuidString: F.episodeFileKey(1, 1)) }
        finder.select()
        try await playerEventually { finder.frame?.cursor.pass == .moments }
        XCTAssertNil(finder.adjacentSeason(forward: true))
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(server.verified.isEmpty)
    }

    func testNewSeriesStartsWithOpeningsThenChecksPreviousEpisodeWithoutPlayback() async throws {
        let harness = DetailHarness([.loaded(F.seriesRecord(), freshness: .fresh)])
        let model = harness.model(F.seriesItem)
        await model.load()
        let server = PlaceServer()
        let finder = try await server.open(model)
        XCTAssertEqual(finder.frame?.cursor.pass, .episodes)
        XCTAssertEqual(finder.search.entries.count, 5)
        XCTAssertEqual(finder.frame?.places.file_id, UUID(uuidString: F.episodeFileKey(1, 1)))
        XCTAssertNil(finder.originalPlace)
        finder.step()
        try await playerEventually { finder.frame?.cursor.entry == 1 }
        finder.unfamiliar()
        try await playerEventually { finder.frame?.cursor.pass == .moments && finder.frame?.cursor.entry == 0 }
        XCTAssertEqual(finder.frame?.mark.start_ms, 0)
        finder.restart(episodes: true)
        try await playerEventually { finder.frame?.cursor.pass == .episodes }
        finder.select()
        try await playerEventually { finder.frame?.cursor.pass == .moments }
        finder.close()
        XCTAssertNil(finder.picture)
        XCTAssertFalse(model.playFromPlace(finder))
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(harness.watch.performed.isEmpty)
        XCTAssertTrue(server.verified.isEmpty)
        XCTAssertTrue(server.limits.values.allSatisfy { $0 == -1 })
        XCTAssertEqual(server.anchors, 0)
    }

    func testEnrolledAnchorIsAHintAndMoviePicturesCannotPassResume() async throws {
        let file = try XCTUnwrap(UUID(uuidString: F.movieFileKey))
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        for (cut, position, usesAnchor) in [("cut", 465_000, true), ("other", 465_000, false), ("cut", 754_000, false)] {
            let server = PlaceServer()
            server.enrolled = true
            server.anchor = StoryPlace(file_id: file, file_revision: cut, position_ms: UInt64(position))
            let finder = try await server.open(model)
            defer { finder.close() }
            XCTAssertEqual(finder.fromAnchor, usesAnchor)
            XCTAssertEqual(server.anchors, 1)
            XCTAssertEqual(finder.frame?.cursor.mark, usesAnchor ? 1 : 0)
            XCTAssertEqual(server.limits[file], 754_000)
            XCTAssertTrue(server.stills.allSatisfy { $0.position_ms < 754_000 })
            XCTAssertTrue(server.verified.isEmpty)
            finder.restart()
            try await playerEventually { finder.frame?.cursor.mark == 0 }
        }
    }

    func testStopDuringSlowScanUsesVisibleFrameAndNeverPlays() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)])
        let model = harness.model(F.movieItem)
        await model.load()
        let server = PlaceServer()
        server.pausedStill = 1_353_000
        let finder = try await server.open(model)
        finder.step()
        try await playerEventually { server.pending != nil && finder.frame?.cursor.mark == 1 }
        defer { server.pending?.resume(); finder.close() }
        finder.startScanning()
        try await playerEventually { finder.loading && finder.scanning }
        finder.unfamiliar()
        XCTAssertEqual(finder.frame?.mark.start_ms, 0)
        XCTAssertEqual(finder.frame?.cursor.pass, .confirm)
        XCTAssertFalse(finder.scanning)
        server.pending?.resume()
        server.pending = nil
        await Task.yield()
        XCTAssertEqual(finder.frame?.mark.start_ms, 0)
        XCTAssertFalse(model.playFromPlace(finder))
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(server.verified.isEmpty)
    }

    func testGrantChangeStaleRevisionAndNavigationRejectPlayback() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)], watch: F.movieInProgress)
        let model = harness.model(F.movieItem)
        await model.load()
        let server = PlaceServer()
        let shown = try XCTUnwrap(model.storyActions)
        server.supported = false
        XCTAssertNil(model.findMyPlace(in: shown, access: try server.access(shown)))
        server.supported = true
        let finder = try await server.open(model)
        defer { finder.close() }
        finder.select()
        server.stale = true
        finder.select()
        try await playerEventually { finder.notice != nil && !finder.committing }
        XCTAssertNil(finder.confirmed)
        XCTAssertTrue(finder.needsRefresh)
        XCTAssertNil(finder.picture)
        XCTAssertNil(finder.frame)
        XCTAssertFalse(model.playFromPlace(finder))
        finder.close()
        server.stale = false
        let fresh = try await server.open(model)
        defer { fresh.close() }
        fresh.select()
        fresh.select()
        try await playerEventually { fresh.confirmed != nil }
        server.current = false
        XCTAssertFalse(model.playFromPlace(fresh))
        server.current = true
        harness.navigator.caller = CallerToken(frame: 9, visit: 1, epoch: 1)
        XCTAssertFalse(model.playFromPlace(fresh))
        XCTAssertTrue(harness.playback.requests.isEmpty)
        XCTAssertTrue(harness.watch.performed.isEmpty)
    }

    func testMissingFileOffersReloadAndNeverOffersBlindPlayback() async throws {
        let harness = DetailHarness([.loaded(.movie(F.movie), freshness: .fresh)])
        let model = harness.model(F.movieItem)
        await model.load()
        let server = PlaceServer()
        server.missing = true
        let shown = try XCTUnwrap(model.storyActions)
        let finder = try XCTUnwrap(model.findMyPlace(in: shown, access: try server.access(shown)))
        defer { finder.close() }
        finder.open()
        try await playerEventually { finder.needsRefresh }
        XCTAssertFalse(finder.canRetry)
        XCTAssertNil(finder.picture)
        XCTAssertNotNil(finder.notice)
        finder.select()
        XCTAssertFalse(model.playFromPlace(finder))
        XCTAssertTrue(server.verified.isEmpty)
        XCTAssertTrue(harness.playback.requests.isEmpty)
    }

    func testMarkValidationRejectsOverlappingPicturesAndAnInclusiveResume() {
        let file = UUID()
        let first = StoryPlaces.Mark(start_ms: 0, still_ms: 50, kind: .chapter)
        let next = StoryPlaces.Mark(start_ms: 80, still_ms: 99, kind: .interval)
        func valid(_ marks: [StoryPlaces.Mark], through limit: UInt64) -> Bool {
            StoryPlaces(file_id: file, file_revision: "cut", duration_ms: 200, marks: marks)
                .valid(for: file, limit: limit)
        }
        XCTAssertTrue(valid([first, next], through: 100))
        XCTAssertFalse(valid([first, next], through: 99))
        XCTAssertFalse(valid([first, .init(start_ms: 50, still_ms: 60, kind: .dialogue)], through: 100))
        XCTAssertFalse(valid([next], through: 100))
        XCTAssertFalse(valid([], through: 100))
        XCTAssertFalse(valid(Array(repeating: first, count: 481), through: 100))
    }
}
