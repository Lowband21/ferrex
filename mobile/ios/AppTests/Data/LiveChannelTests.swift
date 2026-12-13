import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class LiveChannelTests: XCTestCase {
    private let root = "api/v1/channels"
    private let mode = "api/v1/channel-mode"
    private let resolve = "api/v1/media/references:resolve"
    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    private func document(_ index: Int) throws -> NativeResponse {
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelDirectory.body) as? [String: Any])
        let rows = try XCTUnwrap(envelope["data"] as? [[String: Any]])
        envelope["data"] = rows[index]
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope))
    }

    @MainActor
    private func load(_ fixture: CorpusDataFixture) async throws -> ChannelDirectory {
        await fixture.ready()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.json.answer(root + "/capabilities", corpus: ClientCoreCorpus.channelCapabilities)
        fixture.json.answer(root, corpus: ClientCoreCorpus.channelDirectory)
        fixture.json.answer(mode, corpus: ClientCoreCorpus.channelMode)
        return try await fixture.data.features.channels(in: XCTUnwrap(fixture.data.featureSession))
    }

    @MainActor
    func testDirectoryAndDetailNeverActivateOrTakeOverADevice() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        XCTAssertEqual(directory.mode?.onThisDevice, true)
        let card = directory.cards[0]
        let path = root + "/" + card.id
        fixture.json.answer(path, try document(0))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let first = try await fixture.data.features.channel(card, from: directory)
        XCTAssertEqual(first?.rows.first?.route?.item.media, id(0x110))
        XCTAssertEqual(first?.playback?.positionMs, 92_300)
        XCTAssertEqual(fixture.json.paths(), [root + "/capabilities", root, mode, path, resolve])
        XCTAssertFalse(fixture.json.paths().contains(mode + "/commands"))
        let answer = ClientCoreCorpus.movieReference.body
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: answer) as? [String: Any])
        var data = try XCTUnwrap(envelope["data"] as? [String: Any])
        data["items"] = [["media_id": ["Movie": id(0x110)], "library_id": NSNull(), "reference": NSNull()]] as [[String: Any]]
        envelope["data"] = data
        fixture.json.answer(resolve, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let gone = try await fixture.data.features.channel(card, from: directory)
        XCTAssertNil(gone?.rows.first?.title)
        XCTAssertNil(gone?.rows.first?.route)
        XCTAssertNil(gone?.playback)
    }

    @MainActor
    func testPersonalForecastUsesVersionedQueriesAndHidesStaleTitles() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let card = directory.cards[1]
        let path = root + "/" + card.id
        fixture.json.answer(path, try document(1))
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelForecast.body) as? [String: Any])
        var data = try XCTUnwrap(envelope["data"] as? [String: Any])
        data["stale"] = true
        envelope["data"] = data
        fixture.json.answer(path + "/forecast", NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let result = try await fixture.data.features.channel(card, from: directory)
        XCTAssertEqual(result?.forecast?.stale, true)
        XCTAssertEqual(result?.rows.count, 0)
        XCTAssertEqual(fixture.json.count(resolve), 0)
        XCTAssertEqual(fixture.json.requests.last?.query, [
            NativeRequest.QueryItem("limit", "50"), NativeRequest.QueryItem("personal_channels_version", "1"),
            NativeRequest.QueryItem("collection_source_version", "1"),
        ])
    }

    @MainActor
    func testAnUncertainArchiveIsSentOnlyOnceAndOldCardsCannotCrossLogins() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let card = directory.cards[0]
        let path = root + "/" + card.id + "/archive"
        fixture.json.errors[path] = .unreachable
        do {
            _ = try await fixture.data.features.archiveChannel(card, from: directory)
            XCTFail("An unreachable server did not confirm the change")
        } catch ChannelDeliveryError.uncertain {}
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        await fixture.ready()
        do {
            _ = try await fixture.data.features.archiveChannel(card, from: directory)
            XCTFail("An old action escaped")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.requests.last?.evidence, [.reachability])
        XCTAssertEqual(fixture.json.requests.last?.replayAfterRefresh, false)
    }

    @MainActor
    func testSaveRequiresTheOriginalSessionAndClockBeforePreviewExpiry() async throws {
        let fixture = CorpusDataFixture()
        let visit = try await load(fixture)
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        fixture.json.answer(root + "/preview", corpus: ClientCoreCorpus.channelPreview)
        let key = ItemKey(kind: .movie, media: id(0x110), series: nil, library: nil)
        let preview = try await fixture.data.features.previewChannel(title: "Coast", items: [key], from: visit)
        XCTAssertEqual(preview.rows.first?.route?.item.library, CorpusSession.movies)
        do {
            _ = try await fixture.data.features.saveChannel(preview, nowMS: preview.view.expiresMs)
            XCTFail("Expired preview")
        } catch FeatureRequestError.Stale {}
        XCTAssertEqual(fixture.json.count(root), 1)
        fixture.json.answer(root, try document(0))
        let saved = try await fixture.data.features.saveChannel(preview, nowMS: preview.view.expiresMs - 1)
        XCTAssertEqual(saved.channel, id(0xca1))
        XCTAssertEqual(fixture.json.requests.last?.method, .post)
        XCTAssertEqual(fixture.json.requests.last?.replayAfterRefresh, false)
    }

    @MainActor
    func testFollowVerifiesTheSeriesAndProviderAgainWithoutReplayingAnAmbiguousWrite() async throws {
        let fixture = CorpusDataFixture()
        let visit = try await load(fixture)
        fixture.json.answer(root + "/following", NativeResponse(status: 200, body: Data(#"{"status":"success","data":{"members":[]}}"#.utf8)))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.seriesReference)
        fixture.json.answer(root + "/follow", NativeResponse(status: 503))
        let source = fixture.data.features
        let item = ItemKey(kind: .series, media: id(0x201), series: nil, library: CorpusSession.shows)
        let following = try await source.followsSeries(400, in: visit.session)
        XCTAssertFalse(following)
        do {
            _ = try await source.followSeries(item, tmdb: 401, in: visit.session)
            XCTFail("The catalog now points to another series")
        } catch ResponseError.Malformed {}
        XCTAssertEqual(fixture.json.count(root + "/follow"), 0)
        do {
            _ = try await source.followSeries(item, tmdb: 400, in: visit.session)
            XCTFail("Missing receipt")
        } catch ChannelDeliveryError.uncertain {}
        XCTAssertEqual(fixture.json.count(root + "/follow"), 1)
        XCTAssertEqual(fixture.json.count(resolve), 2)
    }

    @MainActor
    func testPlaybackLoginNeverRequestsChannels() async throws {
        let fixture = CorpusDataFixture()
        let owner = CorpusSession.identity()
        let limited = NativeSessionIdentity(authority: owner.authority, access: owner.access, deviceID: owner.deviceID,
                                            deviceSessionID: owner.deviceSessionID, scope: .playback)
        await fixture.ready(limited)
        do {
            _ = try await fixture.data.features.channels(in: XCTUnwrap(fixture.data.featureSession))
            XCTFail("Expected a full login")
        } catch FeatureRequestError.Unsupported {}
        XCTAssertTrue(fixture.json.paths().isEmpty)
    }
}
