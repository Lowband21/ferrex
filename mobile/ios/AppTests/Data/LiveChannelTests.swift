import Foundation
import XCTest
import SwiftUI
import UIKit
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

    private func guideCard(_ value: ChannelCard, title: String? = nil, archived: Bool = false) -> ChannelCard {
        ChannelCard(id: value.id, revision: value.revision, title: title ?? value.title, kind: value.kind,
                    archived: archived, unavailable: value.unavailable, count: value.count, following: value.following)
    }

    private func setting(_ progress: ScheduleProgress, on source: ScheduleSource) -> ScheduleSource {
        ScheduleSource(sourceId: source.sourceId, kind: source.kind, target: source.target, rotation: source.rotation,
                       progress: progress, repeatWhenCaughtUp: source.repeatWhenCaughtUp)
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
    func testSharedProgressNeverWaitsForThePrivateSavedLineup() async throws {
        let fixture = CorpusDataFixture()
        var directory = try await load(fixture)
        let card = directory.cards[0]
        let path = root + "/" + card.id
        XCTAssertTrue(directory.mode?.sessions.contains { $0.channelId == card.id } == true)
        directory.access[card.id] = SharingAccess(visibility: .shared, isOwner: false, progress: .shared,
            bookmark: .init(title: "Together", position: 21_000))
        fixture.json.answer(path, try document(0))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let choice = try await fixture.data.features.channel(card, from: directory)
        XCTAssertNotNil(choice)
        XCTAssertNil(choice?.programme)
        XCTAssertNil(choice?.playback)
        XCTAssertTrue(choice?.editable.isEmpty == true)
        XCTAssertEqual(fixture.json.count(path + "/session"), 0)
        let titles = try await fixture.data.features.currentChannelTitles(from: directory)
        XCTAssertEqual(titles[card.id], "Together")
    }

    @MainActor
    func testReceivedChannelCanOpenButCannotSendAnArchiveCommand() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelDirectory.body) as? [String: Any])
        var rows = try XCTUnwrap(envelope["data"] as? [[String: Any]])
        var first = try XCTUnwrap(rows[0]["definition"] as? [String: Any])
        first["access"] = ["visibility": "shared", "is_owner": false]
        rows[0]["definition"] = first
        envelope["data"] = rows
        fixture.json.answer(root + "/capabilities", corpus: ClientCoreCorpus.channelCapabilities)
        fixture.json.answer(root, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        fixture.json.answer(mode, NativeResponse(status: 404))
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let features = fixture.data.features
        let directory = try await features.channels(in: XCTUnwrap(fixture.data.featureSession))
        let card = try XCTUnwrap(directory.cards.first)
        XCTAssertEqual(directory.access[card.id]?.visibility, .shared)
        XCTAssertFalse(directory.canEdit(card))
        XCTAssertTrue(directory.canEdit(directory.cards[1]))
        envelope["data"] = rows[0]
        fixture.json.answer(root + "/" + card.id, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let opened = try await features.channel(card, from: directory)
        XCTAssertEqual(opened?.rows.first?.route?.item.media, id(0x110))
        let before = fixture.json.paths()
        do {
            _ = try await features.archiveChannel(card, from: directory)
            XCTFail("A viewer cannot archive the owner's programme")
        } catch ChannelDeliveryError.changed {}
        XCTAssertEqual(fixture.json.paths(), before)
    }

    @MainActor
    func testChannelArtChecksTheCurrentGrantAndNeverRetriesALostAcknowledgement() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let features = fixture.data.features
        let card = directory.cards[0]
        func answer(_ data: [String: Any]) throws -> NativeResponse {
            NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": data]))
        }
        fixture.json.answer("api/v1/native-capabilities", try answer([
            "schema_version": 1, "server_id": directory.session.grant.serverId,
            "artwork": ["version": 1, "source_metadata_version": 1],
        ]))
        let issued = try await features.channelCovers(directory)
        let service = try XCTUnwrap(issued)
        let path = "api/v1/artwork/channel/" + card.id
        let stage = "api/v1/artwork/uploads/" + id(0xbeef)
        fixture.json.answer(path, try answer(["revision": 7]), NativeResponse(status: 503))
        fixture.json.answer(stage, try answer(["upload_id": id(0xbeef), "iid": id(0xf00),
                                              "width": 400, "height": 200, "expires_at": "2026-12-29T12:00:00Z"]))
        let base = try await features.channelCover(card, service: service, in: directory)
        XCTAssertEqual(fixture.json.count(stage), 0)
        let selected = ChannelCoverChoice.photo(Data([1, 2, 3]), ChannelCrop(x: 12, y: 1, width: 8000, height: 7500))
        do {
            _ = try await features.saveChannelCover(selected, slot: .backdrop, base: base, in: directory.session)
            XCTFail("An unconfirmed edit cannot be presented as saved")
        } catch {}
        let writes = fixture.json.requests.filter { !$0.replayAfterRefresh && ($0.path == path || $0.path == stage) }
        XCTAssertEqual(writes.map(\.method), [.post, .put, .delete])
        XCTAssertEqual(writes.map(\.path), [stage, path, stage])
        XCTAssertEqual(writes.first?.body, .artwork(Data([1, 2, 3])))
        let captured = fixture.json.requests
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        await fixture.ready()
        do {
            _ = try await features.saveChannelCover(.automatic, slot: .poster, base: base, in: directory.session)
            XCTFail("An old cover escaped its login")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(captured.count, fixture.json.requests.count)
    }

    @MainActor
    func testArtworkSearchKeepsImageKindsAndCannotMixThePreviousSeriesWithTheNewChoice() {
        let route = BrowseDetailRoute(kind: .episode, media: BrowseFixture.id(32), series: BrowseFixture.id(31),
                                      library: BrowseFixture.shows.id)
        let poster = BrowseImageKey(iid: id(223), category: .poster)
        let wide = BrowseImageKey(iid: id(224), category: .backdrop)
        let still = BrowseImageKey(iid: id(225), category: .episode)
        let row = MediaSearchResult(kind: .episode, media: route.media, title: "Light", subtitle: "S01 E01",
                                    poster: still, route: route, isEpisodeMatch: true)
        let images = ChannelArtwork(route: route, image: poster, subtitle: nil, backdrop: wide, still: still)
        XCTAssertEqual(ChannelLibraryArtwork.images(for: row, detail: images, slot: .thumbnail), [still, wide, poster])
        XCTAssertEqual(ChannelLibraryArtwork.images(for: row, detail: images, slot: .backdrop), [wide, still, poster])
        XCTAssertEqual(ChannelLibraryArtwork.images(for: row, detail: images, slot: .poster).first, poster)
        XCTAssertEqual(ChannelLibraryArtwork.images(for: row, detail: nil, slot: .poster), [still])
        let another = BrowseDetailRoute(kind: .episode, media: route.media, series: BrowseFixture.id(47),
                                        library: BrowseFixture.shows.id)
        let old = ChannelArtwork(route: another, image: poster, subtitle: nil)
        XCTAssertTrue(ChannelLibraryArtwork.images(for: row, detail: old, slot: .poster).isEmpty)
    }

    @MainActor
    func testPhotoOrientationAndFramingRoundTripFromTallPosterToWideChannel() throws {
        let original = ArtworkFixtures.image(width: 3200, height: 1600, orientation: 6)
        let jpeg = try ChannelPhoto.prepare(original)
        let image = try XCTUnwrap(UIImage(data: jpeg))
        XCTAssertEqual(image.size, CGSize(width: 1024, height: 2048))
        XCTAssertEqual(image.imageOrientation, .up)
        XCTAssertThrowsError(try ChannelPhoto.prepare(Data("no photo".utf8)))
        let target = CGSize(width: 320, height: 180)
        let ratio = target.width / target.height
        var edits = ChannelFraming()
        edits.zoom = 1.8
        let first = edits.crop(image.size, ratio: ratio)
        let moved = edits.moved(CGSize(width: 400, height: -2400), from: target, crop: first)
        let crop = moved.crop(image.size, ratio: ratio)
        XCTAssertEqual(Int(crop.height) + Int(crop.y), 10000)
        XCTAssertEqual(crop.x, 0)
        let again = ChannelFraming(source: image.size, ratio: ratio, saved: crop).crop(image.size, ratio: ratio)
        XCTAssertLessThanOrEqual(abs(Int(again.height) - Int(crop.height)), 1)
        let frame = HomeChannelArt.placement(image.size, crop: crop, in: target)
        XCTAssertLessThanOrEqual(frame.minX, 0.1)
        XCTAssertGreaterThanOrEqual(frame.maxY, target.height - 0.1)
    }

    @MainActor
    func testDirectoryAndDetailNeverActivateOrTakeOverADevice() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        XCTAssertEqual(directory.mode?.onThisDevice, true)
        let card = directory.cards[0]
        let path = root + "/" + card.id
        fixture.json.answer(path, try document(0))
        var modeEnvelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelMode.body) as? [String: Any])
        let modeData = try XCTUnwrap(modeEnvelope["data"] as? [String: Any])
        let sessions = try XCTUnwrap(modeData["sessions"] as? [[String: Any]])
        modeEnvelope["data"] = try XCTUnwrap(sessions.first)
        fixture.json.answer(path + "/session", NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: modeEnvelope)))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let first = try await fixture.data.features.channel(card, from: directory)
        XCTAssertEqual(first?.rows.first?.route?.item.media, id(0x110))
        XCTAssertEqual(first?.playback?.positionMs, 92_300)
        XCTAssertEqual(first?.current?.resumeMS, 92_300)
        XCTAssertEqual(first?.upcoming.count, 0)
        XCTAssertEqual(fixture.json.paths(), [root + "/capabilities", root + "/standard-desktop/capabilities", root, mode, path, path + "/session", resolve])
        XCTAssertFalse(fixture.json.paths().contains(mode + "/commands"))
        let titles = try await fixture.data.features.currentChannelTitles(from: directory)
        XCTAssertEqual(titles[card.id], "Harbour")
        XCTAssertTrue(GuideFilter.all.includes(card, search: "bour", programme: titles[card.id]))
        XCTAssertFalse(GuideFilter.personal.includes(card, search: "bour", programme: titles[card.id]))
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
        let redacted = try await fixture.data.features.currentChannelTitles(from: directory)
        XCTAssertTrue(redacted.isEmpty)
        XCTAssertFalse(GuideFilter.all.includes(card, search: "bour", programme: redacted[card.id]))
    }

    @MainActor
    func testForecastTurnPositionRequiresAVisibleReference() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let features = fixture.data.features
        let turn = ChannelTurnPosition(number: 2, sourceId: id(0xc01), position: 1, count: 1, coverage: .previewLimit, independent: true)
        let item = ContentId(kind: .movie, mediaId: id(0x110))
        let possible = ChannelProgramme(item: item, key: "second:0", title: "Harbour", durationMs: 91_000,
                                        resumeMs: 0, locked: false, turn: turn)
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.movieReference.body) as? [String: Any])
        var data = try XCTUnwrap(envelope["data"] as? [String: Any])
        data["items"] = [["media_id": ["Movie": id(0x110)], "library_id": NSNull(), "reference": NSNull()]] as [[String: Any]]
        envelope["data"] = data
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let shown = try await features.channelRows([possible], in: directory.session)
        XCTAssertEqual(shown.first?.turn, turn)
        fixture.json.answer(resolve, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let hidden = try await features.channelRows([possible], in: directory.session)
        XCTAssertNil(hidden.first?.turn)
        XCTAssertNil(hidden.first?.title)
        XCTAssertEqual(hidden.first?.id, possible.key)
        XCTAssertFalse(fixture.json.paths().contains(mode + "/commands"))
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
    func testSearchingByCachedSeriesRequiresAVisibleCurrentEpisode() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        await fixture.syncShows()
        let card = directory.cards[1]
        let key = ContentId(kind: .episode, mediaId: id(0x401))
        let session = ChannelSessionView(revision: 3, definitionRevision: card.revision, channelId: card.id,
                                         kind: card.kind, phase: .paused, item: key, currentTitle: "In Perpetuity",
                                         positionMs: 30_000, durationMs: 3_000_000)
        let mode = ChannelModeView(revision: 4, generation: 1, active: nil, onThisDevice: false, sessions: [session])
        let guide = ChannelDirectory(session: directory.session, client: directory.client, cards: [card], mode: mode)
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body) as? [String: Any])
        var data = try XCTUnwrap(envelope["data"] as? [String: Any])
        let references = try XCTUnwrap(data["items"] as? [[String: Any]])
        data["items"] = [references[3]]
        envelope["data"] = data
        fixture.json.answer(resolve, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let titles = try await fixture.data.features.currentChannelTitles(from: guide)
        XCTAssertEqual(titles[card.id], "Severance · In Perpetuity")
        XCTAssertTrue(GuideFilter.all.includes(card, search: "sever", programme: titles[card.id]))
        data["items"] = [["media_id": ["Episode": key.mediaId], "library_id": NSNull(), "reference": NSNull()]] as [[String: Any]]
        envelope["data"] = data
        fixture.json.answer(resolve, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let redacted = try await fixture.data.features.currentChannelTitles(from: guide)
        XCTAssertTrue(redacted.isEmpty)
        XCTAssertEqual(fixture.json.count(resolve), 2)
        XCTAssertEqual(fixture.json.count(self.mode + "/commands"), 0)
    }

    @MainActor
    func testFollowingOpensOneAuthoritativeChannelForRepeatedSourcesWithoutWriting() async throws {
        let fixture = CorpusDataFixture()
        let visit = try await load(fixture)
        let members = [0x201, 0x202].map { source in
            ["channel_id": id(0xca1), "source_id": id(source),
             "canonical_series_key": ["provider": "tmdb", "series_id": 400]] as [String: Any]
        }
        let response = try JSONSerialization.data(withJSONObject: ["status": "success", "data": ["members": members]])
        fixture.json.answer(root + "/following", NativeResponse(status: 200, body: response))
        let channel = try await fixture.data.features.followingChannel(for: 400, in: visit.session)
        XCTAssertEqual(channel, id(0xca1))
        XCTAssertEqual(fixture.json.count(root + "/follow"), 0)
        XCTAssertEqual(fixture.json.count(mode + "/commands"), 0)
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

    @MainActor
    func testRerunsAreAnEditableStartAndRequireAnExplicitProgressChoice() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let client = directory.client
        XCTAssertFalse(client.extras().reruns, "An older server keeps the ordinary guide")
        XCTAssertEqual(ChannelCreation.options(client.support(), reruns: true), [.personal, .reruns, .manual, .collection])
        let model = ChannelEditorModel(intent: .new(.reruns), client: client)
        XCTAssertTrue(model.personal)
        XCTAssertEqual(model.title, "Favorite reruns")
        XCTAssertTrue(model.shuffle)
        XCTAssertEqual(model.turn, .item)
        model.addSource(series: true, id: id(0x201), title: "Seaside")
        XCTAssertEqual(model.sources.first?.progress, .retain)
        XCTAssertTrue(model.sources[0].repeatWhenCaughtUp)
        XCTAssertNotNil(model.issue)
        model.sources[0] = setting(.fromOrdinary, on: model.sources[0])
        XCTAssertNil(model.issue)
        model.addSource(series: false, id: id(0x202), title: "Shows")
        XCTAssertNotNil(model.issue)
        model.sources[1] = setting(.beginning, on: model.sources[1])
        XCTAssertNil(model.issue)
        XCTAssertFalse(fixture.json.paths().contains(mode + "/commands"))
    }

    @MainActor
    func testHistoryOnlyRequestsTheAdvertisedPageAndKeepsRedactions() async throws {
        let fixture = CorpusDataFixture()
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelCapabilities.body) as? [String: Any])
        envelope["data"] = ["version": 1, "recent_activity_version": 1, "presets": [["preset": "future"]]] as [String: Any]
        fixture.json.answer(root + "/standard-desktop/capabilities",
                            NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let directory = try await load(fixture)
        XCTAssertTrue(directory.client.extras().activity)
        XCTAssertFalse(directory.client.extras().episodes)
        let card = directory.cards[0]
        let row: [String: Any] = ["event_id": id(777), "recorded_at_ms": 11400, "kind": "skipped", "occurrence_id": id(779)]
        envelope["data"] = ["version": 1, "channel_id": card.id, "items": [row], "next_cursor": "second+a"] as [String: Any]
        let path = root + "/" + card.id + "/activity"
        fixture.json.answer(path, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        let page = try await fixture.data.features.channelHistory(card, from: directory, cursor: nil)
        XCTAssertEqual(page.events.count, 1)
        XCTAssertEqual(page.events.first?.skipped, true)
        XCTAssertNil(page.events.first?.title)
        XCTAssertNil(page.events.first?.item)
        XCTAssertEqual(page.cursor, "second+a")
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.count(resolve), 0)
        XCTAssertEqual(fixture.json.count(mode + "/commands"), 0)
    }

    func testRepeatedCursorsAndOverlappingHistoryPagesKeepOnlyVerifiedRows() throws {
        var results = GuidePages<String>()
        try results.append(["one", "two"], id: \.self, next: "a")
        XCTAssertThrowsError(try results.append(["three"], id: \.self, next: "a"))
        XCTAssertThrowsError(try results.append(["one"], id: \.self, next: nil))
        XCTAssertEqual(results.rows, ["one", "two"])
        XCTAssertEqual(results.cursor, "a")
        try results.append(["three"], id: \.self, next: nil)
        XCTAssertEqual(results.rows, ["one", "two", "three"])
        XCTAssertThrowsError(try results.append(["four"], id: \.self, next: nil))
    }

    func testWholeSeasonsSpecialsSinglesAndIntervalsShareTheServerUnion() throws {
        let make = ChannelEpisodeRange.window(season:first:last:)
        let specials = try XCTUnwrap(make("0", "", ""))
        let single = try XCTUnwrap(make("1", "2", ""))
        let range = try XCTUnwrap(make("1", "3", "6"))
        XCTAssertEqual(specials.descriptionForGuide, "Season 0")
        XCTAssertEqual(single.descriptionForGuide, "S1 · E2")
        XCTAssertEqual(range.descriptionForGuide, "S1 · E3–E6")
        XCTAssertEqual(normalizedEpisodeRanges(ranges: [range, specials, single]),
                       [specials, ChannelEpisodeRange(season: 1, first: 2, last: 6)])
        XCTAssertNil(make("1", "", "4"))
        XCTAssertNil(make("1", "9", "2"))
        XCTAssertNil(make("-1", "", ""))
        XCTAssertNil(make("2", "65536", ""))
    }

    @MainActor
    func testGuideSearchAndArchiveHaveSeparateScopesAndRespectServerOptions() async throws {
        let directory = try await load(CorpusDataFixture())
        let lineup = directory.cards[0]
        let archived = guideCard(lineup, archived: true)
        XCTAssertTrue(GuideFilter.all.includes(lineup, search: "  coaST "))
        XCTAssertTrue(GuideFilter.finite.includes(lineup, search: ""))
        XCTAssertFalse(GuideFilter.personal.includes(lineup, search: ""))
        XCTAssertTrue(GuideFilter.personal.includes(directory.cards[1], search: ""))
        XCTAssertFalse(GuideFilter.all.includes(archived, search: "Coast"))
        XCTAssertTrue(GuideFilter.archive.includes(archived, search: ""))
        XCTAssertFalse(GuideFilter.archive.includes(archived, search: "other"))
        let caps = directory.client.support()
        XCTAssertEqual(ChannelCreation.options(caps), [.personal, .manual, .collection])
        let limited = ChannelSupport(maxEntries: 50, collections: false, personal: false, maxForecast: 0,
                                     follow: false, takeover: false, itemNavigation: false, retainedResume: false)
        XCTAssertEqual(ChannelCreation.options(limited), [.manual])
    }

    @MainActor
    func testReviewingSavedProgrammingUsesTheAcceptedSelectionAndKeepsRequiredTitles() async throws {
        let fixture = CorpusDataFixture()
        let loaded = try await load(fixture)
        let directory = ChannelDirectory(session: loaded.session, client: loaded.client, cards: loaded.cards, mode: nil)
        let card = directory.cards[0]
        let path = root + "/" + card.id
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: document(0).body) as? [String: Any])
        var row = try XCTUnwrap(envelope["data"] as? [String: Any])
        var definition = try XCTUnwrap(row["definition"] as? [String: Any])
        var preview = try XCTUnwrap(definition["preview"] as? [String: Any])
        var request = try XCTUnwrap(preview["request"] as? [String: Any])
        var entries = try XCTUnwrap(preview["entries"] as? [[String: Any]])
        entries[0]["locked"] = true
        let source = ["kind": "proposal", "proposal_id": id(827)]
        request["source"] = source
        request["policy"] = ["max_entries": 7, "repeat": "stop"] as [String: Any]
        preview["authoring_provenance"] = ["selection": "private"]
        preview["entries"] = entries
        preview["request"] = request
        definition["preview"] = preview
        row["definition"] = definition
        envelope["data"] = row
        fixture.json.answer(path, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope)))
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
        let opened = try await fixture.data.features.channel(card, from: directory)
        let selected = try XCTUnwrap(opened)
        XCTAssertNil(selected.detail.lineup)
        XCTAssertEqual(selected.rows.first?.locked, true)
        let model = ChannelEditorModel(intent: .editing(selected), client: directory.client)
        let before = fixture.json.requests.count
        await model.load(fixture.data.features, in: directory.session)
        XCTAssertEqual(fixture.json.requests.count, before)
        XCTAssertEqual(model.savedSource?.authored(), true)
        XCTAssertEqual(model.limit, 7)
        XCTAssertTrue(model.items.isEmpty)
        model.title = "  Coast again  "
        XCTAssertNil(model.issue)
        request["title"] = "Coast again"
        preview["request"] = request
        preview["preview_id"] = id(0xca2)
        envelope["data"] = preview
        let response = NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope))
        fixture.json.answer(root + "/preview", response)
        let confirmed = try await model.preview(fixture.data.features, from: directory)
        XCTAssertEqual(confirmed.rows.first?.locked, true)
        XCTAssertEqual(confirmed.view.title, "Coast again")
        let sent = try XCTUnwrap(fixture.json.requests.first { $0.path == root + "/preview" })
        guard case .json(let data) = try XCTUnwrap(sent.body) else { return XCTFail("Expected a preview") }
        let actual = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(actual["source"] as? [String: String], source)
        XCTAssertNil(actual["authoring_provenance"])

        // Replacing the source is an explicit editor operation. It must not
        // submit the last proposal preview, or leak its provenance to a new one.
        XCTAssertTrue(model.setSourceReplacement(true))
        XCTAssertNil(model.savedSource)
        XCTAssertNotNil(model.issue)
        XCTAssertEqual(model.replacing, card)
        model.toggle(try XCTUnwrap(selected.rows.first?.route), title: "Harbour")
        model.title = "Coast"
        model.limit = 50
        fixture.json.answer(root + "/preview", corpus: ClientCoreCorpus.channelPreview)
        let replacement = try await model.preview(fixture.data.features, from: directory)
        XCTAssertEqual(replacement.rows.first?.locked, false)
        XCTAssertEqual(replacement.view.title, "Coast")
        model.useFilters = true
        model.matchingTitle = "Afternoon"
        model.title = "Coast again"
        XCTAssertTrue(model.setSourceReplacement(false))
        XCTAssertEqual(model.limit, 7)
        XCTAssertTrue(model.items.isEmpty)
        XCTAssertNil(model.filter)
        XCTAssertEqual(model.savedSource?.authored(), true)
        fixture.json.answer(root + "/preview", response)
        let restored = try await model.preview(fixture.data.features, from: directory)
        XCTAssertEqual(restored.rows.first?.locked, true)
        XCTAssertEqual(restored.view.title, "Coast again")
        model.uncertain = true
        XCTAssertFalse(model.setSourceReplacement(true))
        XCTAssertFalse(fixture.json.requests.contains { $0.method == .put || $0.path == mode + "/commands" })
    }

    @MainActor
    func testStaleEpisodeEditsCanBeUndoneBySeriesEvenWhenTheNextPreviewIsUnavailable() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let model = ChannelEditorModel(intent: .new(.personal), client: directory.client)
        let coast = ChannelSeriesChoice(key: "a", series: id(11), title: "Coast", revision: 5, editable: true, ranges: nil)
        let hills = ChannelSeriesChoice(key: "b", series: id(12), title: "Hills", revision: 4, editable: true, ranges: nil)
        let skip = ChannelEpisodeEdit(key: "a", series: id(11), revision: 5, ranges: [])
        model.setEpisodeEdit(skip, for: hills)
        XCTAssertTrue(model.episodeEdits.isEmpty)
        model.setEpisodeEdit(skip, for: coast)
        model.setEpisodeEdit(ChannelEpisodeEdit(key: "b", series: id(12), revision: 4, ranges: [
            ChannelEpisodeRange(season: 4, first: nil, last: nil)
        ]), for: hills)
        XCTAssertEqual(model.episodeEdits.count, 2)
        model.undoEpisodeEdits(for: "a")
        XCTAssertEqual(model.episodeEdits.count, 1)
        XCTAssertEqual(model.episodeEdits["b"]?.title, "Hills")
        XCTAssertEqual(model.episodeEdits["b"]?.edit.ranges?.first?.season, 4)
        model.setEpisodeEdit(nil, for: hills)
        XCTAssertTrue(model.episodeEdits.isEmpty)
        XCTAssertFalse(fixture.json.requests.contains { $0.method == .put })
    }

    @MainActor
    func testFilterEditorRetainsTheOrderedLibraryScopeAndKeepsInvalidFieldsOutOfReview() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let fields = ChannelLineupFilter(libraries: [CorpusSession.shows, CorpusSession.movies], genre: "Comedy",
                                         title: "Night", minutes: 90)
        let input = ChannelLineupInput(items: [], collection: nil, filter: fields, limit: 12)
        let detail = ChannelDetail(lineup: input, schedule: nil, card: directory.cards[0], programme: [])
        let selection = ChannelSelection(detail: detail, rows: [], forecast: nil, playback: nil, validUntil: nil,
                                         programme: nil, committedCount: 0)
        let draft = ChannelEditorModel(intent: .editing(selection), client: directory.client)
        await draft.load(fixture.data.features, in: directory.session)
        XCTAssertEqual(draft.limit, 12)
        XCTAssertEqual(draft.filter, fields)
        XCTAssertNil(draft.issue)
        draft.useFilters = false
        XCTAssertNotNil(draft.issue)
        draft.useFilters = true
        XCTAssertEqual(draft.filter, fields)
        draft.selectLibrary(id(0xffff), include: true)
        XCTAssertEqual(draft.filter, fields)
        for invalid in ["0", "-2", "90.5", String(UInt64.max)] {
            draft.maximumMinutes = invalid
            XCTAssertNil(draft.filter)
            XCTAssertNotNil(draft.issue)
        }
        draft.maximumMinutes = ""
        draft.selectLibrary(CorpusSession.shows, include: false)
        XCTAssertEqual(draft.filter?.libraries, [CorpusSession.movies])
        draft.selectLibrary(CorpusSession.movies, include: false)
        XCTAssertNotNil(draft.issue)
        XCTAssertEqual(fixture.json.count(root + "/preview"), 0)
    }

    @MainActor
    func testSchedulePreservesSlotsPrecisionAndIndependentProgressWhileEditing() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let card = directory.cards[1]
        let new = ChannelEditorModel(intent: .new(.personal), client: directory.client)
        XCTAssertNotNil(new.issue)
        new.title = " Nights "
        XCTAssertEqual(new.trimmed, "Nights")
        XCTAssertNotNil(new.issue)
        new.addSource(series: true, id: id(0x201), title: "Seaside")
        new.addSource(series: true, id: id(0x201), title: "Seaside")
        XCTAssertNotEqual(new.sources[0].sourceId, new.sources[1].sourceId)
        XCTAssertNil(new.issue)
        new.sources[1] = setting(.retain, on: new.sources[1])
        let saved = ChannelSchedule(shuffle: false, episodes: nil, timeMs: 1_845_006, sources: new.sources)
        let detail = ChannelDetail(lineup: nil, schedule: saved, card: card, programme: [])
        let selection = ChannelSelection(detail: detail, rows: [], forecast: nil, playback: nil, validUntil: nil,
                                         programme: nil, committedCount: 0)
        let edit = ChannelEditorModel(intent: .editing(selection), client: directory.client)
        XCTAssertEqual(edit.kind, .personal)
        XCTAssertFalse(edit.shuffle)
        XCTAssertEqual(edit.turn, .duration)
        XCTAssertEqual(edit.durationMS, saved.timeMs)
        XCTAssertNil(edit.issue)
        edit.sources.reverse()
        XCTAssertEqual(edit.retained, [edit.sources[0].sourceId])
        edit.seconds = "5,07"
        XCTAssertEqual(edit.durationMS, 1_805_070)
        for seconds in ["60", "-1", "1.0001", "1.2.3", " " ] {
            edit.seconds = seconds
            XCTAssertNil(edit.durationMS, seconds)
            XCTAssertNotNil(edit.issue)
        }
        edit.minutes = String(UInt64.max)
        edit.seconds = ""
        XCTAssertNil(edit.durationMS)
        edit.minutes = "0"
        XCTAssertNil(edit.durationMS)
    }

    @MainActor
    func testScheduleReadsNameRepeatedSourcesWithoutStartingPlaybackOrReusingAnOldGrant() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        await fixture.syncShows()
        let features = fixture.data.features
        let model = ChannelEditorModel(intent: .new(.personal), client: directory.client)
        model.addSource(series: true, id: id(0x201), title: "Draft")
        model.addSource(series: true, id: id(0x201), title: "Draft")
        model.addSource(series: false, id: id(0xb1), title: "Draft")
        XCTAssertEqual(model.sources.count, 3)
        fixture.json.answer(resolve, corpus: ClientCoreCorpus.seriesReference)
        fixture.json.answer("api/v1/collections", corpus: ClientCoreCorpus.collectionDirectory)
        let names = await features.scheduleNames(model.sources, in: directory)
        XCTAssertEqual(model.sources.compactMap { names[$0.sourceId] }, ["Severance", "Severance", "Weekend"])
        XCTAssertEqual(fixture.json.count(resolve), 1)
        XCTAssertEqual(fixture.json.count(mode + "/commands"), 0)
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        await fixture.ready()
        let requests = fixture.json.requests.count
        let oldNames = await features.scheduleNames(model.sources, in: directory)
        XCTAssertTrue(oldNames.isEmpty)
        XCTAssertEqual(fixture.json.requests.count, requests)
    }

    @MainActor
    func testForecastExpiryDoesNotDropOrDuplicateTheCommittedTurn() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let card = directory.cards[1]
        let item = ContentId(kind: .movie, mediaId: id(0x110))
        let current = ChannelProgramme(item: item, key: "playing", title: "Bay", durationMs: 90_000, resumeMs: 12_000, locked: false, turn: nil)
        let next = ChannelProgramme(item: item, key: "repeat", title: "Bay", durationMs: 90_000, resumeMs: 0, locked: false, turn: nil)
        let possible = ChannelProgramme(item: item, key: "later", title: "Bay", durationMs: 90_000, resumeMs: 0, locked: false, turn: nil)
        let detail = ChannelDetail(lineup: nil, schedule: nil, card: card, programme: [])
        let saved = ChannelSessionView(revision: 4, definitionRevision: card.revision, channelId: card.id, kind: .personal,
                                       phase: .paused, item: item, currentTitle: current.title, positionMs: 12_000, durationMs: 90_000)
        let programme = ChannelSessionProgramme(session: saved, current: current, remaining: [next], offset: 1,
                                                canMoveFirst: false, incomplete: false, independent: true)
        let forecast = ChannelForecast(programme: [possible], refreshAfterMs: 1000, stale: false, more: false)
        let rows = [current, next, possible].map {
            ChannelRow(id: $0.key, title: $0.title, route: nil, resumeMS: $0.resumeMs, durationMS: $0.durationMs, locked: false)
        }
        let expiry = ContinuousClock.now
        let selection = ChannelSelection(detail: detail, rows: rows, forecast: forecast, playback: saved, validUntil: expiry,
                                         programme: programme, committedCount: 2)
        let fresh = GuideProgramme(selection, at: expiry.advanced(by: .milliseconds(-1)))
        XCTAssertEqual(fresh.current?.id, "playing")
        XCTAssertEqual(fresh.next.map(\.id), ["repeat"])
        XCTAssertEqual(fresh.forecast.map(\.id), ["later"])
        let stale = GuideProgramme(selection, at: expiry)
        XCTAssertTrue(stale.needsForecast)
        XCTAssertEqual(stale.current?.id, "playing")
        XCTAssertEqual(stale.next.map(\.id), ["repeat"])
        XCTAssertTrue(stale.forecast.isEmpty)
        XCTAssertTrue(selection.editable.isEmpty)
    }

    @MainActor
    func testSignOutDropsGuideSearchSelectionAndUnfinishedDraft() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let data = fixture.data.features
        let old = data.channelGuide
        old.selectedID = directory.cards[0].id
        old.search = "Coast"
        old.filter = .archive
        old.draft = ChannelEditorModel(intent: .new(.manual), client: directory.client)
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        XCTAssertFalse(old === data.channelGuide)
        XCTAssertNil(data.channelGuide.selectedID)
        XCTAssertNil(data.channelGuide.draft)
        XCTAssertEqual(data.channelGuide.filter, .all)
        XCTAssertEqual(data.channelGuide.search, "")
    }
    @MainActor
    func testNarrowGuideAndProgrammeRowsGrowWithDynamicType() async throws {
        let fixture = CorpusDataFixture()
        let directory = try await load(fixture)
        let card = guideCard(directory.cards[0], title: "A long evening of adventures under the midnight sun")
        let row = ChannelRow(id: "watch", title: card.title, route: nil, resumeMS: nil, durationMS: nil, locked: false)
        var heights = [Int]()
        for size in [DynamicTypeSize.large, .accessibility5] {
            let view = VStack(alignment: .leading, spacing: 12) {
                GuideRow(card: card, mode: directory.mode, open: {}, archive: {})
                Divider()
                ProgrammeLine(row: row, number: 1, prominent: true)
                ChannelProgress(position: 3_623_000, duration: 9_900_000)
            }
            .padding(16)
            .fixedSize(horizontal: false, vertical: true)
            .frame(width: 320, alignment: .leading)
            .background(ShellPalette.canvas)
            .environment(\.colorScheme, .dark)
            .environment(\.dynamicTypeSize, size)
            let renderer = ImageRenderer(content: view)
            renderer.proposedSize = ProposedViewSize(width: 320, height: nil)
            renderer.scale = 1
            let image = try XCTUnwrap(renderer.cgImage)
            XCTAssertEqual(image.width, 320)
            XCTAssertGreaterThan(image.height, 170)
            heights.append(image.height)
        }
        XCTAssertGreaterThan(heights[1], heights[0])
        XCTAssertEqual(GuideInk.time(3_623_000), "1:00:23")
    }
}
