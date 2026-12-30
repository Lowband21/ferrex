import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Library Browse orders from the catalog index over the session's seam: the
/// capabilities, one library's request built by client-core, client-core's
/// check of the answer against it through the real exports, the session's
/// checks that stay in Swift, the bounded `preparing` retry, the join to the
/// library sync cache, and a read that outlives its view.
///
/// client-core's corpus has one single-library answer (library …a1's movies
/// for the default query), which the read must admit. The other scoped
/// answers and the capabilities below are written in the shape the server's
/// handlers serialise (`catalog::capabilities()`, `AllLibraryIndicesResponse`),
/// with the normalized query in the corpus answer's own shape; the corpus's
/// all-libraries and no-library answers are used where the request's check
/// must refuse what a request-blind decode accepts. The capabilities'
/// tolerance and refusals are in `IndexCapabilitiesReadTests`.
final class LiveLibraryIndexTests: XCTestCase {
    private func id(_ n: Int) -> String { LibraryFixtures.id(n) }

    /// Where client-core's request is sent.
    private let indexPath = "api/v1/libraries/indices/all"

    private let requestID = LibraryFixtures.id(0xbeef)
    private let movies = BrowseLibrary(id: BrowseID(CorpusSession.movies)!, name: "Movies", kind: .movies)
    private let shows = BrowseLibrary(id: BrowseID(CorpusSession.shows)!, name: "Shows", kind: .series)

    private static let sorts = ["title", "date_added", "created_at", "release_date", "last_watched", "rating", "runtime",
                                "popularity", "bitrate", "file_size", "content_rating", "resolution"]
    private static let filterModes = ["media_type", "genres_any", "year_range", "rating_range", "resolution_range",
                                      "watch_status", "title_overview_search", "content_ratings_any"]

    /// `catalog::capabilities()` as the capabilities handler serialises it.
    private func capabilities(schema: Int = 1, sorts: [String] = LiveLibraryIndexTests.sorts, maxMembers: Int = 100_000) -> NativeResponse {
        let quoted = { (list: [String]) in list.map { "\"\($0)\"" }.joined(separator: ",") }
        return NativeResponse(status: 200, body: Data((#"{"status":"success","data":{"schema_version":\#(schema),"#
            + #""all_libraries_v1":true,"card_summaries_v1":true,"library_scoped_indices_v1":true,"#
            + #""home_row_windows_v1":true,"supported_sorts":[\#(quoted(sorts))],"#
            + #""supported_filter_modes":[\#(quoted(Self.filterModes))],"max_members":\#(maxMembers)}}"#).utf8))
    }

    /// The default query's normalized form for one library, in the corpus answer's shape.
    private func normalized(_ library: String, kind: String = "movie", sort: String = "title",
                            order: String = "ascending") -> String {
        #"{"expression":null,"filters":{"genres":[],"library_ids":["\#(library)"],"media_type":"\#(kind)","#
            + #""rating_range":null,"resolution_range":null,"watch_status":null,"year_range":null},"search":null,"#
            + #""sort":{"order":"\#(order)","primary":"\#(sort)","secondary":null}}"#
    }

    /// One library's index answer: `keys` of `kind` in `library`, in order.
    private func scoped(_ keys: [String], kind: String = "Movie", library: String = CorpusSession.movies,
                        requestID: String? = nil, policy: Int = 7, total: Int? = nil, other: (Int, Int) = (0, 0),
                        groups: String = "[]", sortValues: String = "[]", normalized query: String? = nil) -> NativeResponse {
        let items = keys.map { #"{"library_id":"\#(library)","media_id":{"\#(kind)":"\#($0)"}}"# }
        let positions = keys.indices.map(String.init).joined(separator: ",")
        let own = #"{"matched":\#(keys.count),"total":\#(total ?? keys.count)}"#
        let rest = #"{"matched":\#(other.0),"total":\#(other.1)}"#
        let counts = kind == "Movie" ? #"{"movies":\#(own),"series":\#(rest)}"# : #"{"movies":\#(rest),"series":\#(own)}"#
        let partitions = kind == "Movie" ? #""movies":[\#(positions)],"series":[]"# : #""movies":[],"series":[\#(positions)]"#
        let body = #"{"status":"success","data":{"complete":true,"counts":\#(counts),"items":[\#(items.joined(separator: ","))],"#
            + #"\#(partitions),"sort_groups":\#(groups),"sort_values":\#(sortValues),"normalized_query":\#(query ?? normalized(library, kind: kind.lowercased())),"#
            + #""observation":{"authority":{"corpus_revision":11,"policy_revision":\#(policy),"server_id":"\#(CorpusSession.server)"},"#
            + #""member_count":\#(keys.count),"ordered_membership_hash":"lab-v1:members","query_hash":"lab-v1:query"},"#
            + #""request_id":"\#(requestID ?? self.requestID)","schema_version":1,"#
            + #""stamp":{"account_id":"\#(CorpusSession.account)","catalog_sequence":42,"corpus_revision":11,"#
            + #""policy_revision":\#(policy),"server_id":"\#(CorpusSession.server)","watch_sequence":9}}}"#
        return NativeResponse(status: 200, body: Data(body.utf8))
    }

    @MainActor
    private func fixture() async -> (CorpusDataFixture, LiveLibraryCatalog) {
        let fixture = CorpusDataFixture()
        let fixedID = requestID
        fixture.data.makeRequestID = { fixedID }
        fixture.data.pause = { _ in }
        fixture.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities())
        await fixture.ready()
        return (fixture, LiveLibraryCatalog(data: fixture.data))
    }

    private func json(_ data: Data?, file: StaticString = #filePath, line: UInt = #line) throws -> JSONValue {
        try JSONDecoder().decode(JSONValue.self, from: XCTUnwrap(data, file: file, line: line))
    }

    private func body(_ request: NativeRequest?) -> Data? {
        if case .json(let data)? = request?.body { return data }
        return nil
    }

    private func page(_ outcome: LibraryQueryOutcome, file: StaticString = #filePath, line: UInt = #line) -> LibraryQueryPage? {
        guard case .success(let page) = outcome else {
            XCTFail("Expected a page, got \(outcome)", file: file, line: line)
            return nil
        }
        return page
    }

    /// The default query: one request for the library, cards in the
    /// server's order from the cached batches, and the capabilities kept for
    /// the next query.
    @MainActor
    func testTheServersOrderComesWithCardsFromTheCache() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x102), id(0x101)]))
        let response = await catalog.query(LibraryBrowseQuery(), in: movies)
        let page = try XCTUnwrap(page(response.outcome))
        XCTAssertEqual(page.query, LibraryBrowseQuery().canonical())
        XCTAssertEqual(page.counts, LibraryIndexCounts(total: 2, matched: 2))
        XCTAssertEqual(page.cards.map(\.title), ["Paddington 2", "Arrival"])
        XCTAssertEqual(page.cards.map(\.key), ["movie:\(CorpusSession.movies):\(id(0x102))",
                                              "movie:\(CorpusSession.movies):\(id(0x101))"])
        let arrival = page.cards[1]
        XCTAssertEqual(arrival.subtitle, "101 min")
        XCTAssertEqual(arrival.route, BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x101))!, library: movies.id))
        XCTAssertEqual(arrival.poster, BrowseImageKey(iid: id(0x9101), category: .poster))
        XCTAssertEqual(arrival.facts, BrowseCardFacts(runtimeMinutes: 101, genres: ["Science Fiction", "Drama"],
                                                      synopsis: "Linguists meet visitors."))
        XCTAssertEqual(response.capabilities?.availableSortFields.count, 12)
        XCTAssertEqual(response.status?.freshness, .fresh)

        let read = try XCTUnwrap(fixture.json.requests.last)
        XCTAssertEqual(fixture.json.paths(), [LiveLibraryIndex.capabilitiesPath, indexPath])
        XCTAssertEqual(read.method, .post)
        XCTAssertEqual(read.evidence, [.reachability, .accessRefusal])
        XCTAssertEqual(try json(body(read)), try json(Data((#"{"schema_version":1,"request_id":"\#(requestID)","#
            + #""library_id":"\#(CorpusSession.movies)","filters":{"media_type":"movie","genres":[],"year_range":null,"#
            + #""rating_range":null,"resolution_range":null,"watch_status":null,"search":null,"sort":"title","#
            + #""order":"ascending"},"expected":null}"#).utf8)))

        _ = await catalog.query(LibraryBrowseQuery(sort: .dateAdded, direction: .descending), in: movies)
        XCTAssertEqual(fixture.json.count(LiveLibraryIndex.capabilitiesPath), 1, "Capabilities are kept for the scope")
    }

    /// client-core's corpus answer to this read (`catalog_index_library/movies.json`,
    /// rendered from the server's types with a real observation) answers the
    /// request client-core builds for Browse's default query.
    @MainActor
    func testTheCorpusAnswerToThisReadIsAdmitted() async throws {
        let (fixture, catalog) = await fixture()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbef1) }
        fixture.json.answer(indexPath, FakeJSONServer.response(ClientCoreCorpus.catalogIndexLibraryMovies))
        let response = await catalog.query(LibraryBrowseQuery(), in: movies)
        let page = try XCTUnwrap(page(response.outcome))
        XCTAssertEqual(page.counts, LibraryIndexCounts(total: 2, matched: 2))
        XCTAssertEqual(page.cards.map(\.title), ["Arrival", "Paddington 2"])
        let source = try XCTUnwrap(page.saveSource)
        XCTAssertEqual(source.session, fixture.data.featureSession)
        XCTAssertEqual(source.requestID, id(0xbef1))
        let actions = try CollectionAuthoringHandle.decode(grant: source.session.grant, status: 200, retryAfter: nil,
                                                            body: ClientCoreCorpus.collectionActions.body)
        let confirmed = try source.capture.confirmed(authoring: actions, status: 200, retryAfter: nil,
                                                      body: ClientCoreCorpus.collectionPreview.body)
        XCTAssertEqual(Int(confirmed.count()), page.counts.matched)
    }

    /// A query that narrows membership is sent with every filter, as Android
    /// encodes it, and its echo must name every one of them.
    @MainActor
    func testANarrowingQueryIsSentWholeAndMustBeEchoedWhole() async throws {
        let (fixture, catalog) = await fixture()
        let query = LibraryBrowseQuery(sort: .rating, direction: .descending, genres: [" Science Fiction", "drama"],
                                       yearRange: BrowseScalarRange(min: 2010, max: 2020),
                                       watchStatus: .recentlyWatched(days: 30), search: " visitors ")
        let echoed = #"{"expression":null,"filters":{"genres":["drama","science fiction"],"#
            + #""library_ids":["\#(CorpusSession.movies)"],"media_type":"movie","rating_range":null,"#
            + #""resolution_range":null,"watch_status":{"RecentlyWatched":{"days":30}},"#
            + #""year_range":{"max":2020,"min":2010}},"#
            + #""search":{"fields":["title","overview"],"fuzzy":false,"text":"visitors"},"#
            + #""sort":{"order":"descending","primary":"rating","secondary":null}}"#
        fixture.json.answer(indexPath, scoped([id(0x101)], total: 2, sortValues: "[8750]", normalized: echoed))
        let response = await catalog.query(query, in: movies)
        let page = try XCTUnwrap(page(response.outcome))
        XCTAssertEqual(page.counts, LibraryIndexCounts(total: 2, matched: 1), "A narrowing query matches part of the library")
        XCTAssertEqual(page.cards.map(\.title), ["Arrival"])
        let facts = try XCTUnwrap(page.cards.first?.libraryMetadata)
        XCTAssertEqual(facts.caption(wide: false, genres: [])?.primary, "8.8/10")
        let wide = try XCTUnwrap(facts.caption(wide: true, genres: ["Drama"]))
        XCTAssertTrue(wide.primary.hasPrefix("8.8/10 · 1h 41m"), wide.primary)
        XCTAssertTrue(wide.secondary.hasSuffix("Drama"))
        XCTAssertEqual(try json(body(fixture.json.requests.last)), try json(Data((#"{"schema_version":1,"#
            + #""request_id":"\#(requestID)","library_id":"\#(CorpusSession.movies)","filters":{"media_type":"movie","#
            + #""genres":["drama","science fiction"],"year_range":{"min":2010,"max":2020},"rating_range":null,"#
            + #""resolution_range":null,"watch_status":{"RecentlyWatched":{"days":30}},"search":"visitors","#
            + #""sort":"rating","order":"descending"},"expected":null}"#).utf8)))

        // An echo missing a filter, or with another value, is another query.
        for wrong in [echoed.replacingOccurrences(of: #""drama","#, with: ""),
                      echoed.replacingOccurrences(of: #""fuzzy":false"#, with: #""fuzzy":true"#),
                      echoed.replacingOccurrences(of: #""days":30"#, with: #""days":31"#)] {
            fixture.json.answer(indexPath, scoped([id(0x101)], total: 2, normalized: wrong))
            let refused = await catalog.query(query, in: movies)
            XCTAssertEqual(refused.outcome, .failure(LiveLibraryIndex.mismatch), wrong)
        }
        // A value of another type never reaches that comparison: the query is a strict request type
        // too, so client-core's decode refuses the whole answer.
        for mistyped in [echoed.replacingOccurrences(of: #""fuzzy":false"#, with: #""fuzzy":0"#),
                         echoed.replacingOccurrences(of: #""days":30"#, with: #""days":"30""#)] {
            fixture.json.answer(indexPath, scoped([id(0x101)], total: 2, normalized: mistyped))
            let refused = await catalog.query(query, in: movies)
            XCTAssertEqual(refused.outcome, .failure(ClientCoreReadFailure.response(.Malformed).message), mistyped)
        }
    }

    /// client-core compares the echoed query once the server's type has read
    /// it, so an echo that leaves out its null keys is the same query, where
    /// the Swift read compared the JSON and refused it. The server always
    /// writes those nulls.
    @MainActor
    func testAnEchoWithoutItsNullKeysIsTheSameQuery() async throws {
        let (fixture, catalog) = await fixture()
        let bare = #"{"filters":{"genres":[],"library_ids":["\#(CorpusSession.movies)"],"media_type":"movie"},"#
            + #""sort":{"order":"ascending","primary":"title"}}"#
        fixture.json.answer(indexPath, scoped([id(0x101), id(0x102)], normalized: bare))
        let response = await catalog.query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(try XCTUnwrap(page(response.outcome)).cards.map(\.title), ["Arrival", "Paddington 2"])
    }

    /// Valid indexes that do not answer the read: client-core's own
    /// all-libraries and no-library answers, and one library's answer wrong in
    /// one part each, refused by client-core's check against the request
    /// (`Mismatch`) or, for the stamp's grant, by the session's check. Browse
    /// says the answer did not match, apart from one it cannot read, and each
    /// refusal forgets the capabilities.
    @MainActor
    func testAnAnswerThatDoesNotAnswerTheReadDidNotMatch() async throws {
        let (fixture, catalog) = await fixture()
        let defaultID = requestID
        @MainActor
        func refused(_ answer: NativeResponse, requestID: String? = nil, _ label: String,
                     file: StaticString = #filePath, line: UInt = #line) async {
            if let requestID { fixture.data.makeRequestID = { requestID } }
            fixture.json.answer(indexPath, answer)
            let before = fixture.json.count(LiveLibraryIndex.capabilitiesPath)
            let response = await catalog.query(LibraryBrowseQuery(), in: movies)
            XCTAssertEqual(response.outcome, .failure(LiveLibraryIndex.mismatch), label, file: file, line: line)
            _ = await catalog.query(LibraryBrowseQuery(), in: movies)
            XCTAssertEqual(fixture.json.count(LiveLibraryIndex.capabilitiesPath), before + 2,
                           "\(label): the refusal forgot the capabilities", file: file, line: line)
            fixture.data.makeRequestID = { defaultID }
        }
        await refused(FakeJSONServer.response(ClientCoreCorpus.catalogIndexAllLibraries), requestID: id(0xbeef),
                      "all libraries: two libraries and both kinds")
        await refused(FakeJSONServer.response(ClientCoreCorpus.catalogIndexNoReadableLibrary), requestID: id(0xbef0),
                      "no readable library: no normalized query")
        await refused(scoped([id(0x101)], requestID: id(0xbee0)), "another request's answer")
        await refused(scoped([id(0x101)], policy: 8), "another policy revision")
        await refused(scoped([id(0x101)], library: CorpusSession.shows), "keys of another library")
        await refused(scoped([id(0x201)], kind: "Series"), "keys of the other kind")
        await refused(scoped([id(0x101)], other: (0, 3)), "the other partition is not empty")
        await refused(scoped([id(0x101)], total: 5), "the default query matches the whole partition")
        await refused(scoped([id(0x101)], normalized: normalized(CorpusSession.movies, sort: "date_added")), "another sort")
        await refused(scoped([id(0x101)], normalized: normalized(CorpusSession.shows)), "another library's query")
        await refused(scoped([id(0x101)], normalized: "null"), "no normalized query")

        fixture.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities(maxMembers: 1))
        await refused(scoped([id(0x101), id(0x102)]), "more keys than the advertised maximum")
    }

    /// The check that stays in Swift once client-core took an answer
    /// (`IndexAuthority`): the stamp's account, server, policy and corpus must
    /// each be the session grant's. The read above refuses another policy
    /// revision with the same "did not match" text client-core's `Mismatch`
    /// gives, so each part is checked here on its own.
    func testTheStampMustNameTheGrantInEveryPart() {
        let authority = IndexAuthority(grant: LibraryScope(CorpusSession.identity()).grant)
        func stamp(account: String = CorpusSession.account, server: String = CorpusSession.server,
                   policy: Int64 = 7, corpus: Int64 = 11) -> CatalogIndexStamp {
            CatalogIndexStamp(accountId: account, serverId: server, policyRevision: policy, corpusRevision: corpus,
                              catalogSequence: 42, watchSequence: 9)
        }
        XCTAssertTrue(authority.admits(stamp()), "the grant's own stamp")
        XCTAssertFalse(authority.admits(stamp(account: id(0xacd))), "another account")
        XCTAssertFalse(authority.admits(stamp(server: id(0x5f))), "another server")
        XCTAssertFalse(authority.admits(stamp(policy: 8)), "another policy revision")
        XCTAssertFalse(authority.admits(stamp(corpus: 12)), "another corpus revision")
    }

    /// `preparing` is asked again, unchanged, after its wait, at most three
    /// times; then Browse says the library is preparing.
    @MainActor
    func testPreparingIsAskedAgainABoundedNumberOfTimes() async throws {
        let (fixture, catalog) = await fixture()
        let pauses = Pauses()
        fixture.data.pause = { seconds in await pauses.add(seconds) }
        let preparing = FakeJSONServer.response(ClientCoreCorpus.errorCatalogIndexPreparing)
        fixture.json.answer(indexPath, preparing, preparing, scoped([id(0x101)]))
        let ready = await catalog.query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(try XCTUnwrap(page(ready.outcome)).cards.map(\.title), ["Arrival"])
        let waited = await pauses.seconds
        XCTAssertEqual(waited, [1, 1])
        let reads = fixture.json.requests.filter { $0.path == indexPath }
        XCTAssertEqual(reads.count, 3)
        XCTAssertEqual(Set(reads.map { body($0) }).count, 1, "Asked again unchanged")

        fixture.json.answer(indexPath, preparing)
        let still = await catalog.query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(still.outcome, .preparing(retryAfterSeconds: 1))
        XCTAssertEqual(fixture.json.count(indexPath), 3 + 4)
        let all = await pauses.seconds
        XCTAssertEqual(all.count, 2 + 3)

        // A preparing body without the server's Retry-After is not its answer: no retry.
        fixture.json.answer(indexPath, NativeResponse(status: 409, body: preparing.body))
        let nearMiss = await catalog.query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(nearMiss.outcome, .failure(ClientCoreReadFailure.response(.Conflict(code: nil)).message))
        XCTAssertEqual(fixture.json.count(indexPath), 3 + 4 + 1)
    }

    /// The endpoint's refusals map to Browse's states with the copy the
    /// handle documents; a server without the service or the query is unsupported.
    @MainActor
    func testRefusalsAndUnsupportedServersReachBrowseTyped() async throws {
        let (fixture, catalog) = await fixture()
        @MainActor
        func outcome(_ answer: NativeResponse) async -> LibraryQueryOutcome {
            fixture.json.answer(indexPath, answer)
            return await catalog.query(LibraryBrowseQuery(), in: movies).outcome
        }
        let changed = await outcome(FakeJSONServer.response(ClientCoreCorpus.errorReasonToken))
        XCTAssertEqual(changed, .failure("The library changed while it was read. Retry the selected library."))
        let noRoute = await outcome(NativeResponse(status: 404))
        XCTAssertEqual(noRoute, .unsupported(LiveLibraryIndex.unsupportedServer))
        let scope = await outcome(NativeResponse(status: 404, body: Data(
            #"{"error":{"message":"index_scope_unavailable","status":404}}"#.utf8)))
        XCTAssertEqual(scope, .failure("This library is not available to this account."))
        let upgrade = await outcome(NativeResponse(status: 409, body: Data(
            #"{"error":{"message":"index_upgrade_required","status":409}}"#.utf8)))
        XCTAssertEqual(upgrade, .unsupported("This server needs a newer Ferrex app to sort and filter libraries."))
        let busy = await outcome(NativeResponse(status: 429, headers: ["Retry-After": "30"]))
        XCTAssertEqual(busy, .failure("The server is busy. Retry in 30 seconds."))
        fixture.json.errors[indexPath] = .unreachable
        let unreachable = await outcome(scoped([id(0x101)]))
        XCTAssertEqual(unreachable, .failure("The server could not be reached. Retry."))

        // Capabilities: none, an unadvertised sort, an unusable schema.
        let other = CorpusDataFixture()
        await other.ready()
        let none = await LiveLibraryCatalog(data: other.data).query(LibraryBrowseQuery(), in: movies)
        XCTAssertNil(none.capabilities)
        XCTAssertEqual(none.outcome, .unsupported(LiveLibraryIndex.unsupportedServer))
        XCTAssertEqual(other.json.paths(), [LiveLibraryIndex.capabilitiesPath])
        let narrow = LiveLibraryCatalog(data: other.data)
        other.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities(sorts: ["title"]))
        let unadvertised = await narrow.query(LibraryBrowseQuery(sort: .rating, direction: .descending), in: movies)
        XCTAssertEqual(unadvertised.outcome, .unsupported(LiveLibraryIndex.unsupportedQuery))
        XCTAssertEqual(unadvertised.capabilities?.availableSortFields, [.title])
        other.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities(schema: 2))
        let unusable = await narrow.query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(unusable.outcome, .unsupported(LiveLibraryIndex.unsupportedQuery))
        XCTAssertEqual(other.json.count(indexPath), 0)

        // A busy capabilities read says how long the server asked to wait, read as client-core reads it.
        other.json.answer(LiveLibraryIndex.capabilitiesPath, NativeResponse(status: 503, headers: ["Retry-After": " 30\t"]))
        let busyCapabilities = await LiveLibraryCatalog(data: other.data).query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(busyCapabilities.outcome, .failure("The server is busy. Retry in 30 seconds."))
        // A server whose index service answers 501 is unsupported too, as Android reads it.
        other.json.answer(LiveLibraryIndex.capabilitiesPath, NativeResponse(status: 501))
        let notImplemented = await LiveLibraryCatalog(data: other.data).query(LibraryBrowseQuery(), in: movies)
        XCTAssertEqual(notImplemented.outcome, .unsupported(LiveLibraryIndex.unsupportedServer))
        XCTAssertNil(notImplemented.capabilities)
        XCTAssertEqual(other.json.count(indexPath), 0)
    }

    /// Every position of the server's order stays (Android's live Browse): a
    /// key the cache holds for this library shows its card, any other key a
    /// card that says it is not cached yet and still opens the item; with no
    /// key in a cache a sync can fill, the page has the counts and no cards.
    @MainActor
    func testTheJoinKeepsEveryPositionOfTheServersOrder() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x101), id(0x999)],
                                               groups: #"[{"start":0,"label":"A"},{"start":1,"label":"M"}]"#))
        let partialResponse = await catalog.query(LibraryBrowseQuery(), in: movies)
        let partial = try XCTUnwrap(page(partialResponse.outcome))
        XCTAssertEqual(partial.counts, LibraryIndexCounts(total: 2, matched: 2))
        XCTAssertEqual(partial.cards.map(\.title), ["Arrival", "Not cached yet"])
        let uncached = partial.cards[1]
        let index = try XCTUnwrap(partial.groupIndex)
        XCTAssertEqual(index.requestID, requestID)
        XCTAssertEqual(index.position(of: uncached.key), 1)
        XCTAssertEqual(index.groups[index.group(at: 1)].label, "M")
        XCTAssertEqual(uncached.key, "movie:\(CorpusSession.movies):\(id(0x999))")
        XCTAssertEqual(uncached.subtitle, "Movie")
        XCTAssertEqual(uncached.route, BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x999))!, library: movies.id))
        XCTAssertNil(uncached.poster)

        fixture.json.answer(indexPath, scoped([id(0x201)], kind: "Series", library: CorpusSession.shows))
        let unsyncedResponse = await catalog.query(LibraryBrowseQuery(), in: shows)
        let unsynced = try XCTUnwrap(page(unsyncedResponse.outcome))
        XCTAssertEqual(unsynced.counts, LibraryIndexCounts(total: 1, matched: 1))
        XCTAssertEqual(unsynced.cards, [], "No key is cached: the counts without cards")
        await fixture.syncShows()
        let synced = await catalog.query(LibraryBrowseQuery(), in: shows)
        let card = try XCTUnwrap(page(synced.outcome)?.cards.first)
        XCTAssertEqual(card.title, "Severance")
        XCTAssertEqual(card.subtitle, "5 episode(s)")
        XCTAssertEqual(card.route, BrowseDetailRoute(kind: .series, media: BrowseID(id(0x201))!, library: shows.id))

        // A cached movie of another library is not this library's card.
        let stray = CorpusDataFixture()
        stray.library.movies[CorpusSession.movies] = [1: (1, [CorpusDataFixture.arrival, LibraryFixtures.Movie(
            id: id(0x103), library: CorpusSession.shows, title: "Misfiled")])]
        let strayID = requestID
        stray.data.makeRequestID = { strayID }
        stray.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities())
        stray.json.answer(indexPath, scoped([id(0x103), id(0x101)]))
        await stray.ready()
        let misfiledResponse = await LiveLibraryCatalog(data: stray.data).query(LibraryBrowseQuery(), in: movies)
        let misfiled = try XCTUnwrap(page(misfiledResponse.outcome))
        XCTAssertEqual(misfiled.cards.map(\.title), ["Not cached yet", "Arrival"])
        XCTAssertEqual(misfiled.cards[0].route, BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x103))!, library: movies.id))

        // A movie cache that repeats an identity is not used at all, and a sync would not change it:
        // every position says it is not cached yet and still opens its movie.
        let repeated = CorpusDataFixture()
        repeated.library.movies[CorpusSession.movies] = [1: (1, [CorpusDataFixture.arrival]),
                                                         2: (1, [CorpusDataFixture.arrival, CorpusDataFixture.paddington])]
        repeated.data.makeRequestID = { strayID }
        repeated.json.answer(LiveLibraryIndex.capabilitiesPath, capabilities())
        repeated.json.answer(indexPath, scoped([id(0x101), id(0x102)]))
        await repeated.ready()
        let ambiguousResponse = await LiveLibraryCatalog(data: repeated.data).query(LibraryBrowseQuery(), in: movies)
        let ambiguous = try XCTUnwrap(page(ambiguousResponse.outcome))
        XCTAssertEqual(ambiguous.counts, LibraryIndexCounts(total: 2, matched: 2))
        XCTAssertEqual(ambiguous.cards.map(\.title), ["Not cached yet", "Not cached yet"])
        XCTAssertEqual(ambiguous.cards.map(\.route), [
            BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x101))!, library: movies.id),
            BrowseDetailRoute(kind: .movie, media: BrowseID(id(0x102))!, library: movies.id),
        ])
    }

    /// The Libraries owner over the live catalog: a series library whose
    /// archive is not synced has its order's counts and no cards, which the
    /// screen shows as the library's status with Retry sync; Retry sync syncs
    /// the archive and the order then has its cards.
    @MainActor
    func testRetrySyncFillsAnUnsyncedSeriesLibrarysOrder() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x101), id(0x102)]),
                            scoped([id(0x201)], kind: "Series", library: CorpusSession.shows))
        let model = LibraryBrowseModel(catalog: catalog, viewports: BrowseViewportRetention())
        model.bind(CorpusSession.identity().authority)
        await model.load()
        XCTAssertEqual(model.currentPage?.cards.map(\.title), ["Arrival", "Paddington 2"])
        let library = try XCTUnwrap(model.libraries.first { $0.kind == .series })
        await model.selectLibrary(library)
        let unsynced = try XCTUnwrap(model.currentPage)
        XCTAssertEqual(unsynced.counts, LibraryIndexCounts(total: 1, matched: 1))
        XCTAssertTrue(unsynced.cards.isEmpty, "The screen shows the library's status with Retry sync")
        XCTAssertNil(model.controls.error)

        await model.retrySync()
        XCTAssertEqual(model.selectedLibrary, library)
        XCTAssertEqual(model.currentPage?.cards.map(\.title), ["Severance"])
        XCTAssertEqual(model.status.freshness, .fresh)
    }

    @MainActor
    func testLibraryPageCannotResumeAfterWithdrawalAndRebindingTheSameGrant() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x201)], kind: "Series", library: CorpusSession.shows))
        fixture.json.held = [LiveLibraryIndex.capabilitiesPath]
        let target = shows
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let work = Task { await catalog.query(LibraryBrowseQuery(), in: target) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        fixture.data.follow(.ready(CorpusSession.identity()))
        fixture.json.release()
        let page = await work.value
        if case .success = page.outcome { XCTFail("A withdrawn page cannot reach a new access interval") }
        XCTAssertEqual(fixture.json.paths(), [LiveLibraryIndex.capabilitiesPath])
        XCTAssertEqual(capture.events.filter { $0.phase == .libraryPage }.map(\.outcome), [.cancelled])
        await fixture.data.librariesReady()
        _ = await catalog.query(LibraryBrowseQuery(), in: target)
        XCTAssertEqual(fixture.json.count(LiveLibraryIndex.capabilitiesPath), 2)
        XCTAssertEqual(fixture.json.count(indexPath), 1)
    }


    @MainActor
    func testLibraryWithdrawalCancelsThePageWithoutMeasuringASecondRead() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x201)], kind: "Series", library: CorpusSession.shows))
        fixture.json.held = [LiveLibraryIndex.capabilitiesPath]
        let target = shows
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let work = Task { await catalog.query(LibraryBrowseQuery(), in: target) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.failed(.accessRejected(server: LibraryFixtures.server, refusal: .forbidden)))
        fixture.json.release()
        let page = await work.value
        if case .success = page.outcome { XCTFail("A withdrawn index cannot report success") }
        _ = await catalog.libraries()
        _ = await catalog.query(LibraryBrowseQuery(), in: target)
        XCTAssertEqual(fixture.json.paths(), [LiveLibraryIndex.capabilitiesPath])
        XCTAssertEqual(capture.events.map(\.phase), [.libraryPage])
        XCTAssertEqual(capture.events.first?.outcome, .cancelled)

        // The catalog remains available while the existing grant covers an outage.
        await fixture.ready()
        fixture.data.follow(.failed(.unavailable(server: LibraryFixtures.server, cause: .unreachable,
                                                 cachedContent: true, retryAtUS: nil)))
        let visible = await catalog.libraries()
        XCTAssertFalse(visible.libraries.isEmpty)
        XCTAssertEqual(capture.events.filter { $0.phase == .libraryVisible }.map(\.use), [.first])
    }

    /// Leaving Libraries cancels the view's task while the order is read; the
    /// read is the session's and still ends with the order, not with an
    /// error that nothing reads again.
    @MainActor
    func testAViewThatGoesAwayMidReadDoesNotStopTheRead() async throws {
        let (fixture, catalog) = await fixture()
        fixture.json.answer(indexPath, scoped([id(0x101)]))
        fixture.json.held = [indexPath]
        let capture = PlaybackProbeCapture()
        capture.start()
        defer { capture.stop() }
        let library = movies
        let view = Task { await catalog.query(LibraryBrowseQuery(), in: library) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1, "The index read is in flight")
        view.cancel()
        fixture.json.release()
        let response = await view.value
        XCTAssertEqual(try XCTUnwrap(page(response.outcome)).cards.map(\.title), ["Arrival"])
        XCTAssertEqual(capture.events.filter { $0.phase == .libraryPage }.map(\.outcome), [.completed])
    }

    /// The largest index the server answers (100,000 keys) is decoded and
    /// checked against its request by client-core, checked against the
    /// session and read window by window off the main actor, timed for the
    /// record (a `ferrex-index-answer` line in the test log). No cache holds
    /// the keys, so the page has the counts and no cards.
    @MainActor
    func testTheLargestIndexIsCheckedOffTheMainActor() async throws {
        let count = 100_000
        let answer = ClientCoreAnswer(scoped((0..<count).map { id(0x100000 + $0) }))
        let query = try XCTUnwrap(LibraryBrowseQuery().canonical())
        let offered = try decodeCatalogIndexCapabilities(status: 200, retryAfter: nil, body: capabilities().body)
        let request = try CatalogIndexRequest(requestId: requestID, scope: .library(libraryId: CorpusSession.movies, kind: .movie),
                                              query: XCTUnwrap(query.catalogIndexQuery), capabilities: offered, expected: nil)
        let target = IndexTarget(library: CorpusSession.movies, kind: .movie, query: query)
        let authority = IndexAuthority(grant: LibraryScope(CorpusSession.identity()).grant)
        let started = ContinuousClock.now
        let read = await Task.detached {
            LibraryIndexReading.read(answer, request: request, target: target, authority: authority, cache: .movies(nil))
        }.value
        let whole = ContinuousClock.now - started
        guard case .joined(.success(let page)) = read else { return XCTFail("Expected a checked index, got \(read)") }
        XCTAssertEqual(page.counts, LibraryIndexCounts(total: count, matched: count))
        XCTAssertEqual(page.cards.count, 0)
        print("ferrex-index-answer bytes=\(answer.body.count) decode_answer_check_windows=\(whole)")
    }
}

/// The waits a `preparing` retry asked for.
private actor Pauses {
    private(set) var seconds: [UInt64] = []

    func add(_ value: UInt64) {
        seconds.append(value)
    }
}
