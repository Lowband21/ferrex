import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Live Home over the session's seam: the server's capabilities and Home, as
/// client-core's fixtures render them, through the real FerrexConnectFfi
/// export, checked against the session's grant and placed with the library
/// sync cache.
final class LiveHomeFeedTests: XCTestCase {
    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    @MainActor
    private func sourceAware(_ fixture: CorpusDataFixture) {
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeSourcesEveryRow)
    }

    @MainActor
    private func ready(_ outcome: HomeFeedOutcome, file: StaticString = #filePath, line: UInt = #line) -> HomeSnapshot? {
        guard case .ready(let snapshot) = outcome else {
            XCTFail("Expected a ready Home, got \(outcome)", file: file, line: line)
            return nil
        }
        return snapshot
    }

    @MainActor
    func testCancelledStartupCannotClaimTheNextSessionsFirstLibraryTiming() async throws {
        let fixture = CorpusDataFixture()
        let data = fixture.data
        let identity = CorpusSession.identity()
        data.follow(.ready(identity))
        // Both transitions happen on this actor before startup gets its turn.
        data.follow(.signedOut(server: identity.authority.server, reason: .signedOut))
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        await data.repository.settled()
        await fixture.ready(identity)
        let ready = capture.events.filter { $0.phase == .libraryReady }
        XCTAssertEqual(ready.map(\.use), [.first])
        XCTAssertFalse(ready.contains { $0.outcome == .cancelled })
    }

    @MainActor
    func testHomeWorkWithdrawnBeforeSendingDoesNotReachTheNextSession() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        fixture.json.held = [LiveHomeFeed.capabilitiesPath]
        let capture = PlaybackProbeCapture()
        defer { capture.stop() }
        let withdrawal = Task { @MainActor in
            fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
            let sent = fixture.json.paths().count
            capture.start()
            fixture.json.held = []
            fixture.json.release()
            return sent
        }
        _ = await home.home()
        let sent = await withdrawal.value
        XCTAssertEqual(fixture.json.paths().count, sent)
        XCTAssertFalse(capture.events.contains { $0.phase == .home || $0.phase == .homeCapabilities })
    }

    @MainActor
    func testHomeReadCannotResumeAfterWithdrawalAndRebindingTheSameGrant() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        fixture.json.held = [LiveHomeFeed.capabilitiesPath]
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let work = Task { await home.home() }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        fixture.data.follow(.ready(CorpusSession.identity()))
        fixture.json.release()
        let result = await work.value
        if case .ready = result { XCTFail("A withdrawn read cannot publish in a new access interval") }
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath])
        let events = capture.events.filter { [.homeCapabilities, .homeRows, .homePlacement, .home].contains($0.phase) }
        XCTAssertEqual(events.map(\.phase), [.homeCapabilities, .home])
        XCTAssertTrue(events.allSatisfy { $0.outcome == .cancelled })
        await fixture.data.librariesReady()
        let current = await home.home()
        XCTAssertNotNil(ready(current))
    }


    @MainActor
    func testHomeCannotReportCompletionOrStartRowsAfterAccessWithdrawal() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        fixture.json.held = [LiveHomeFeed.capabilitiesPath]
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let work = Task { await home.home() }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        XCTAssertNotNil(fixture.data.scope, "The grant is remembered for recovery")
        fixture.json.release()
        let result = await work.value
        if case .ready = result { XCTFail("A withdrawn read cannot publish a Home snapshot") }
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath])
        XCTAssertEqual(capture.events.map(\.phase), [.homeCapabilities, .home])
        XCTAssertTrue(capture.events.allSatisfy { $0.outcome == .cancelled })
    }

    /// Leaving Home cancels the view's task while the read is in flight; the
    /// read is the session's and still ends with Home, not with an error that
    /// nothing reads again.
    @MainActor
    func testAViewThatGoesAwayMidReadDoesNotStopTheRead() async throws {
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        fixture.json.held = ["api/v1/home"]
        let home = LiveHomeFeed(data: fixture.data)
        let view = Task { await home.home() }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1, "The Home read is in flight")
        view.cancel()
        fixture.json.release()
        let outcome = await view.value
        XCTAssertEqual(try XCTUnwrap(ready(outcome)).rows.count, 6)
        let feed = capture.events.filter { [.homeCapabilities, .homeRows, .homePlacement, .home].contains($0.phase) }
        XCTAssertEqual(feed.map(\.phase), [.homeCapabilities, .homeRows, .homePlacement, .home])
        XCTAssertTrue(feed.allSatisfy { $0.outcome == .completed && $0.elapsedMS != nil })
        XCTAssertEqual(feed.last?.use, .first)
    }

    /// The capabilities choose the source-aware read; its answer's rows reach
    /// Browse in the server's order with their states, and a movie the movie
    /// library holds is placed there while uncached series items stay unplaced.
    @MainActor
    func testHomeReadsTheServersRowsThroughTheExport() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        let outcome = await home.home()
        let snapshot = try XCTUnwrap(ready(outcome))

        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath, "api/v1/home"])
        let read = try XCTUnwrap(fixture.json.requests.last)
        XCTAssertEqual(read.method, .get)
        XCTAssertEqual(read.accept, .json)
        XCTAssertEqual(read.query, [.init("include_hidden", "true"), .init("limit", "20"), .init("sources_version", "2"),
                                    .init("channel_resume_version", "1")])
        XCTAssertEqual(read.evidence, [.reachability, .accessRefusal])

        XCTAssertEqual(snapshot.rows.map(\.key), ["continue_watching", "channels", "recently_added",
                                                  "collection_000000000000400080000000000000c0", "unwatched_series",
                                                  "top_rated"])
        XCTAssertEqual(snapshot.rows.map(\.kind), [.continueWatching, .channels, .collection, .collection, .collection,
                                                   .collection])
        XCTAssertEqual(snapshot.rows.map(\.state), [.ready, .ready, .ready, .ready, .hidden, .unavailable])
        XCTAssertEqual(snapshot.rows.map(\.position), [0, 1, 2, 3, 4, 5])
        XCTAssertEqual(snapshot.rows[3].collection, BrowseID(id(0xc0)))
        XCTAssertEqual(snapshot.rows[5].unavailableReason, "home_evaluation_timeout")
        XCTAssertTrue(snapshot.rows[4].hidden)

        let continuing = snapshot.rows[0].items
        XCTAssertEqual(continuing.map(\.title), ["Arrival", "Severance"])
        let arrival = continuing[0]
        XCTAssertEqual(arrival.id, "movie:" + id(0x101))
        XCTAssertEqual(arrival.media, BrowseMediaRef(kind: .movie, media: BrowseID(id(0x101))!,
                                                     library: BrowseID(CorpusSession.movies)))
        XCTAssertEqual(arrival.poster, BrowseImageKey(iid: id(0x9101), category: .poster))
        XCTAssertEqual(arrival.backdrop, BrowseImageKey(iid: id(0xb101), category: .backdrop))
        XCTAssertEqual(arrival.watch?.state, .inProgress)
        XCTAssertEqual(arrival.watch?.positionSeconds, 1800)
        XCTAssertEqual(arrival.watch?.durationSeconds, 5400)
        XCTAssertEqual(try XCTUnwrap(arrival.watch?.progress), 1.0 / 3.0, accuracy: 0.0001)
        XCTAssertEqual(arrival.playback, HomePlayback(target: arrival.media, hint: .resume))
        // The series archive is not synced: Severance and its next episode stay unplaced.
        let severance = continuing[1]
        XCTAssertEqual(severance.media, BrowseMediaRef(kind: .series, media: BrowseID(id(0x201))!, library: nil))
        XCTAssertEqual(severance.playback?.hint, .nextEpisode)
        XCTAssertEqual(severance.playback?.target, BrowseMediaRef(kind: .episode, media: BrowseID(id(0x401))!, library: nil))

        let presented = HomePresentation.project(status: .ready, snapshot: snapshot, error: nil)
        XCTAssertEqual(presented.rows.map(\.key), ["continue_watching", "channels", "recently_added",
                                                   "collection_000000000000400080000000000000c0", "top_rated"],
                       "Include the authorized shelf and omit hidden rows")
        XCTAssertEqual(presented.rows[1].channels.map(\.id), [id(0xc1), id(0xc2)])
        XCTAssertEqual(presented.rows[1].channels.map(\.title), ["Following", "Shorts"])
        XCTAssertEqual(presented.rows[1].channels.first?.poster, BrowseImageKey(iid: id(0xa1), category: .poster))
        XCTAssertEqual(presented.rows[0].rail.map(\.id), [arrival.id, "channel:" + id(0xc3), severance.id])
        let weekend = try XCTUnwrap(presented.rows[0].channels.first)
        XCTAssertEqual(weekend.backdrop, BrowseImageKey(iid: id(0xb3), category: .backdrop))
        let slot = try XCTUnwrap(weekend.slot)
        let artwork = try XCTUnwrap(slot.backdrop)
        let area = HomeChannelArt.placement(CGSize(width: 2000, height: 1000), crop: artwork,
                                            in: CGSize(width: 180, height: 100))
        XCTAssertEqual(area, CGRect(x: -10, y: 0, width: 200, height: 100))
        let item = ContentId(kind: .movie, mediaId: id(0x101))
        func fact(session: Int = 0xd3, revision: UInt64 = 7, phase: ChannelPhase = .paused,
                  present: Bool = true) -> ChannelHomeFact {
            ChannelHomeFact(channel: id(0xc3), title: "Weekend films", kind: .finite, session: id(session),
                            revision: revision, phase: phase, programme: present ? item : nil,
                            programmeTitle: present ? "Arrival" : nil)
        }
        XCTAssertEqual(slot.progress(for: fact()), 0.25)
        XCTAssertNil(slot.progress(for: fact(revision: 8)))
        XCTAssertNil(slot.progress(for: fact(session: 0xd4)))
        XCTAssertNil(slot.progress(for: fact(phase: .exhausted)))
        XCTAssertNil(slot.progress(for: fact(phase: .playing, present: false)))
        let cards = presented.rows[0].cards
        XCTAssertEqual(cards[0].open, BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x101))!,
                                                         library: BrowseID(CorpusSession.movies)!))
        XCTAssertNil(cards[1].open, "An episode the cache cannot place opens nothing")
    }

    @MainActor
    func testVisibleChannelSummariesShareOneReadAndNeverRequestSavedOrDepartedCards() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let root = "api/v1/channels"
        let path = root + "/home-summaries"
        let id = self.id(0xc3)
        let user = fixture.data.features
        fixture.json.answer(root + "/capabilities", corpus: ClientCoreCorpus.channelCapabilities)
        func answer(_ payload: [String: Any]) throws -> NativeResponse {
            let envelope: [String: Any] = ["status": "success", "data": payload]
            return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope))
        }
        let caps: [String: Any] = ["version": 1, "presets": [], "home_summaries_version": 1]
        fixture.json.answer(root + "/standard-desktop/capabilities", try answer(caps))
        let message: [String: Any] = ["version": 1, "mode": ["revision": 0, "generation": 0],
                                      "unavailable_channel_ids": [id], "cards": []]
        fixture.json.answer(path, try answer(message))
        let rows = HomeGuideRows()
        let first = UUID()
        let second = UUID()
        let departed = UUID()
        rows.show(first, channel: id, features: user)
        rows.show(second, channel: id, features: user)
        rows.show(departed, channel: self.id(0xc1), features: user)
        rows.hide(first)
        rows.hide(departed)
        let deadline = ContinuousClock.now.advanced(by: .seconds(3))
        while rows.unavailable.isEmpty && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertEqual(rows.unavailable, Set([id]))
        XCTAssertTrue(rows.details.isEmpty)
        XCTAssertEqual(fixture.json.paths(), [root + "/capabilities", root + "/standard-desktop/capabilities", path])
        guard case .json(let bytes) = fixture.json.requests.last?.body else { return XCTFail("Missing visible channel list") }
        let query = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(query["channel_ids"] as? [String], [id])
        rows.reset()
        XCTAssertTrue(rows.unavailable.isEmpty)
        fixture.json.held = [path]
        rows.show(second, channel: id, features: user)
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        rows.reset()
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        fixture.json.release()
        await fixture.ready()
        XCTAssertTrue(rows.details.isEmpty)
        XCTAssertTrue(rows.unavailable.isEmpty)
    }

    /// Once the series archive is cached, series, seasons and episodes are
    /// placed in it, with their series.
    @MainActor
    func testACachedSeriesArchivePlacesSeriesSeasonsAndEpisodes() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready()
        await fixture.syncShows()
        let outcome = await LiveHomeFeed(data: fixture.data).home()
        let snapshot = try XCTUnwrap(ready(outcome))
        let shows = BrowseID(CorpusSession.shows)
        let series = BrowseID(id(0x201))
        let severance = snapshot.rows[0].items[1]
        XCTAssertEqual(severance.media, BrowseMediaRef(kind: .series, media: series!, library: shows))
        XCTAssertEqual(severance.playback?.target, BrowseMediaRef(kind: .episode, media: BrowseID(id(0x401))!,
                                                                   series: series, library: shows))
        let collection = snapshot.rows[3].items
        XCTAssertEqual(collection.map(\.media.kind), [.season, .episode])
        XCTAssertEqual(collection[0].media, BrowseMediaRef(kind: .season, media: BrowseID(id(0x301))!, series: series,
                                                           library: shows))
        XCTAssertEqual(collection[1].media.route, BrowseDetailRoute(kind: .episode, media: BrowseID(id(0x401))!,
                                                                    series: series, library: shows!))
        // Andor is in no cached library.
        XCTAssertNil(snapshot.rows[2].items[1].media.library)
    }

    /// A library the grant does not permit places nothing, even when cached.
    @MainActor
    func testAnUnpermittedLibraryPlacesNothing() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready(CorpusSession.identity(permitted: [CorpusSession.shows]))
        let outcome = await LiveHomeFeed(data: fixture.data).home()
        let snapshot = try XCTUnwrap(ready(outcome))
        XCTAssertNil(snapshot.rows[0].items[0].media.library)
    }

    /// The legacy capabilities choose the legacy read, whose answer decodes;
    /// capabilities without Home, or of another server, make Home unsupported.
    @MainActor
    func testCapabilitiesChooseTheReadOrMakeHomeUnsupported() async throws {
        let fixture = CorpusDataFixture()
        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesLegacyHome)
        fixture.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeLegacy)
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        let legacyOutcome = await home.home()
        let legacy = try XCTUnwrap(ready(legacyOutcome))
        XCTAssertEqual(legacy.rows.count, 4)
        XCTAssertEqual(fixture.json.requests.last?.query, [.init("include_hidden", "true"), .init("limit", "20")])

        fixture.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesNoHome)
        let none = await home.home()
        XCTAssertEqual(none, .unsupported)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1, "No Home read without a Home service")

        let other = CorpusDataFixture()
        other.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        await other.ready(CorpusSession.identity(serverID: id(0x5f)))
        let foreign = await LiveHomeFeed(data: other.data).home()
        XCTAssertEqual(foreign, .unsupported, "Another server's capabilities")
        XCTAssertEqual(other.json.paths(), [LiveHomeFeed.capabilitiesPath])
    }

    /// The answer must name the grant's revisions (the handle leaves this to
    /// its caller), and must answer the read that was sent.
    @MainActor
    func testAnswersOfAnotherGrantOrReadAreRefused() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        await fixture.ready(CorpusSession.identity(policy: 8))
        let home = LiveHomeFeed(data: fixture.data)
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let mismatched = await home.home()
        XCTAssertEqual(mismatched, .refused(ClientCoreReadFailure.mismatch.message))
        let feed = capture.events.filter { [.homeCapabilities, .homeRows, .homePlacement, .home].contains($0.phase) }
        XCTAssertEqual(feed.map(\.phase), [.homeCapabilities, .homeRows, .home])
        XCTAssertEqual(feed.map(\.outcome), [.completed, .failed, .failed])

        let corpus = CorpusDataFixture()
        corpus.json.answer(LiveHomeFeed.capabilitiesPath, corpus: ClientCoreCorpus.homeCapabilitiesSourceAware)
        corpus.json.answer("api/v1/home", corpus: ClientCoreCorpus.homeLegacy)
        await corpus.ready(CorpusSession.identity(corpus: 11))
        let unanswered = await LiveHomeFeed(data: corpus.data).home()
        XCTAssertEqual(unanswered, .failure(ClientCoreReadFailure.response(.Malformed).message),
                       "A legacy answer does not answer the source-aware read")
    }

    /// Refusals reach Home typed, with the status, token and wait they carry
    /// and never the server's words.
    @MainActor
    func testRefusalsAndOutagesBecomeHomeFailures() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let home = LiveHomeFeed(data: fixture.data)
        fixture.json.answer(LiveHomeFeed.capabilitiesPath,
                            NativeResponse(status: 503, headers: ["Retry-After": "5"], body: Data("busy".utf8)))
        let busy = await home.home()
        XCTAssertEqual(busy, .failure("The server is busy. Retry in 5 seconds."))

        sourceAware(fixture)
        fixture.json.answer("api/v1/home", NativeResponse(
            status: 409, body: Data(#"{"error":{"message":"home_authority_changed","status":409}}"#.utf8)))
        let changed = await home.home()
        XCTAssertEqual(changed, .refused(ClientCoreReadFailure.response(.Conflict(code: "home_authority_changed")).message))

        fixture.json.answer("api/v1/home", NativeResponse(
            status: 422, body: Data(#"{"error":{"message":"A private title","status":422}}"#.utf8)))
        let refused = await home.home()
        XCTAssertEqual(refused, .failure("The server refused the request (HTTP 422)."))

        fixture.json.errors["api/v1/home"] = .unreachable
        let unreachable = await home.home()
        XCTAssertEqual(unreachable, .failure("The server could not be reached. Retry."))

        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        let signedOut = await home.home()
        XCTAssertEqual(signedOut, .failure("Sign in to load Home."))
    }

    /// The composed app uses the shared resolver for cold Home demand. This
    /// fixture has two unavailable targets and a season and episode in Shows.
    @MainActor
    func testTheComposedAppShowsLiveHome() async throws {
        let fixture = CorpusDataFixture()
        sourceAware(fixture)
        let path = "api/v1/media/references:resolve"
        fixture.json.answer(path, corpus: ClientCoreCorpus.mediaReferences)
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        fixture.library.held = ["api/v1/libraries/" + CorpusSession.movies + "/movie-batches:fetch"]
        defer {
            fixture.library.held.removeAll()
            fixture.library.release()
        }
        let runtime = FakeSessionRuntime(state: .ready(CorpusSession.identity()))
        let data = fixture.data
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(), shellStore: nil, restoreReader: nil,
            preferences: UserDefaultsPreferenceStore(suiteName: "ferrex.live-home.tests.\(UUID().uuidString)"),
            makeData: { _ in data.makeClientData() }))
        app.start()
        let browse = try XCTUnwrap(app.browse)
        let home = try XCTUnwrap(browse.home)
        await home.loadIfNeeded()
        XCTAssertEqual(home.presentation.status, .ready)
        XCTAssertEqual(home.presentation.rows.first?.cards.map(\.title), ["Arrival", "Severance"])
        let shelf = "collection_000000000000400080000000000000c0"
        let movie = "movie:" + id(0x101)
        let show = "series:" + id(0x201)
        let episode = "episode:" + id(0x401)
        home.setVisible(true, row: "continue_watching", card: movie)
        home.setVisible(true, row: "recently_added", card: "series:" + id(0x202))
        home.setVisible(true, row: shelf, card: "season:" + id(0x301))
        home.setVisible(true, row: shelf, card: episode)
        let deadline = ContinuousClock.now + .seconds(3)
        while home.route(row: shelf, card: episode) == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(5))
        }
        let route = try XCTUnwrap(home.route(row: shelf, card: episode))
        XCTAssertEqual(route.library.value, CorpusSession.shows)
        XCTAssertEqual(route.series?.value, id(0x201))
        XCTAssertEqual(home.route(row: "continue_watching", card: show), route)
        XCTAssertEqual(home.playRequest(row: "continue_watching", card: show)?.hint, .nextEpisode)
        XCTAssertNil(home.route(row: "continue_watching", card: movie))
        XCTAssertEqual(fixture.json.requests.last?.method, .post)
        XCTAssertEqual(fixture.json.requests.last?.evidence, [.reachability, .accessRefusal])
        fixture.library.held.removeAll()
        fixture.library.release()
        await data.librariesReady()
        await home.loadIfNeeded()
        XCTAssertNil(home.route(row: "continue_watching", card: movie), "The explicit unavailable answer wins")
        XCTAssertEqual(fixture.json.paths(), [LiveHomeFeed.capabilitiesPath, "api/v1/home", path])
        XCTAssertFalse(fixture.library.paths().contains { $0.contains("series-bundles") })

        // Tap the series card. Its action names a specific episode. Navigation
        // and detail should use that placement without resolving it again.
        let shell = app.shell
        let records = try XCTUnwrap(app.detail?.services.records)
        let rail = try XCTUnwrap(home.presentation.rows.first { $0.kind == .continueWatching })
        let card = try XCTUnwrap(rail.cards.first { $0.key == show })
        let actions = HomeCardActions(row: rail.key, store: browse, model: home,
                                      navigator: PhoneShellBrowseNavigator(shell: shell))
        let open = try XCTUnwrap(actions.open(card))
        let root = shell.view.top.id
        browse.viewports.record(BrowseViewport(item: rail.key, index: 0), for: HomeScreen.viewportKey)
        open()
        XCTAssertEqual(shell.view.top.surface, .detail(item: route.item))
        guard case .loaded(.episode(let selected, _, _), _) = await records.record(for: route.item) else {
            return XCTFail("The cold Home action did not open its next episode")
        }
        XCTAssertEqual(selected.id, id(0x401))
        XCTAssertEqual(fixture.library.paths().filter { $0.contains("series-bundles") },
                       ["api/v1/libraries/" + CorpusSession.shows + "/series-bundles:fetch"])
        shell.back(.explicit)
        XCTAssertEqual(shell.view.top.id, root)
        XCTAssertEqual(shell.takeAnchor(for: root), ViewportAnchor(item: rail.key, index: 0, offset: 0))
        await home.loadIfNeeded()
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.count("api/v1/home"), 1)
    }
}
