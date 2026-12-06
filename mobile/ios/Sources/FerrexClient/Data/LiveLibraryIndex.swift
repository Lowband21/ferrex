import Foundation
import FerrexFoundation
import FerrexConnectFfi

/// Library Browse orders from the server's prepared catalog index (LIB-04), as
/// Android's `LibraryIndexController.load` reads one library:
///
/// - `GET api/v1/libraries/indices/capabilities` says which sorts and filters
///   the server prepares. client-core exports no decoder for it yet, so it is
///   read here into `LibraryIndexCapabilities` as Android reads it (defaults
///   for absent fields, at most 64 KiB, 404 or 501 meaning no index service).
///   It is kept for the bound scope for five minutes and dropped after any
///   failed read, as Android keeps it.
/// - `POST api/v1/libraries/indices/all` for one library and kind, with the
///   canonical query. Its answer is decoded by client-core's
///   `CatalogIndexHandle`, which checks the response on its own. A `preparing`
///   refusal is asked again, unchanged, after its wait, at most
///   `preparingRetries` times.
/// - Then the checks the handle leaves to its caller, as Android's
///   `LibraryCatalogResponse.validate` makes them: the request id; the stamp's
///   account, server, policy and corpus against the grant; at most the
///   advertised maximum; every key of the requested kind and library, the
///   other partition empty, and a query that does not narrow membership
///   matching the library's whole partition; and the normalized query the
///   server echoes equal to the one the request implies. The handle does not
///   expose `normalized_query`, so that check reads it from the same bytes.
///   The observation proof is not checked: Android checks it only on the
///   all-libraries collection read, never on a library's Browse order.
/// - The index returns positions only, and every position stays, as
///   Android's live Browse keeps them (`movieIndexCard`, `seriesIndexCard`):
///   a key the library sync cache holds for this library shows its cached
///   card; any other key (not cached yet, or cached under another library)
///   shows a card that says it is not cached yet and still opens the item. A
///   movie cache with repeated identities is not used, so every position of
///   its order shows such a card. Android fills those cards from its card
///   summaries; iOS has no card-summary read, so when a cache that a sync can
///   fill holds none of the keys (a series library before its archive is
///   synced) the page carries the counts without cards, and Browse shows the
///   library's status with Retry sync, which syncs the archive.
/// - The decode, the checks and the join run off the main actor; an answer
///   that arrives after the scope changed is dropped.
/// - The read is the session's, not the view's: leaving Libraries cancels the
///   view's task, and a read cancelled with it would end as an error that
///   nothing reads again. A session change still ends it (the seam answers
///   stale, and every await re-checks the scope).
@MainActor
final class LiveLibraryIndex {
    nonisolated static let capabilitiesPath = "api/v1/libraries/indices/capabilities"
    nonisolated static let indexPath = "api/v1/libraries/indices/all"
    nonisolated static let capabilitiesMaxBytes = 64 * 1024
    /// Android's `LIBRARY_INDEX_MAX_MEMBERS`, the server's `ALL_LIBRARY_INDEX_LIMIT`.
    nonisolated static let maxMembers = 100_000
    nonisolated static let capabilitiesLifetime: Duration = .seconds(300)
    /// `preparing` answers asked again before Browse says the library is preparing.
    nonisolated static let preparingRetries = 3

    nonisolated static let unsupportedServer = "This server does not support library sorting and filters"
    nonisolated static let unsupportedQuery = "This server cannot apply the complete library query"
    nonisolated static let mismatch = "Library index query, identity, scope or completeness did not match"

    private var negotiated: (scope: LibraryScope, value: LibraryIndexCapabilities, at: ContinuousClock.Instant)?
    private let clock = ContinuousClock()

    /// The server's order for `query` in `library`, with the capabilities it
    /// was checked against (when they were read).
    func read(_ query: LibraryBrowseQuery, in library: BrowseLibrary, data: LiveClientData, scope: LibraryScope) async
        -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) {
        let work = Task { @MainActor () throws -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) in
            try await self.fetch(query, in: library, data: data, scope: scope)
        }
        do {
            return try await work.value
        } catch {
            return (nil, .failure("The library read stopped. Retry."))
        }
    }

    private func fetch(_ query: LibraryBrowseQuery, in library: BrowseLibrary, data: LiveClientData,
                       scope: LibraryScope) async throws
        -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) {
        let stale = LibraryQueryOutcome.failure(ClientCoreReadFailure.transport(.stale).message)
        guard let canonical = query.canonical() else {
            return (nil, .failure("Library query bounds are invalid; request not submitted"))
        }
        let capabilities: LibraryIndexCapabilities
        switch try await negotiate(data, scope) {
        case .read(let value): capabilities = value
        case .refused(let outcome): return (nil, outcome)
        }
        guard data.scope == scope else { return (nil, stale) }
        guard capabilities.supports(canonical) else {
            negotiated = nil
            return (capabilities, .unsupported(Self.unsupportedQuery))
        }
        let request = IndexRequest(requestID: data.makeRequestID(), library: library.id.value,
                                   kind: library.kind == .movies ? .movie : .series, query: canonical)
        guard let body = try? request.body() else { return (capabilities, .failure(Self.mismatch)) }
        let native = NativeRequest(.post, path: Self.indexPath, body: .json(body), accept: .json,
                                   evidence: [.reachability, .accessRefusal])
        let expectation = IndexExpectation(request: request, grant: scope.grant, permitted: scope.permitted,
                                           maximum: min(capabilities.maxMembers, Self.maxMembers))
        // The cards come from the cache as it is now: the caller synced a movie library first.
        let cache = await IndexCache.load(request, data: data, scope: scope)
        var asked = 0
        while true {
            guard data.scope == scope else { return (nil, stale) }
            let answer: ClientCoreAnswer
            switch try await ClientCoreReads.exchange(data.send, native) {
            case .failure(let failure):
                negotiated = nil
                return (capabilities, .failure(failure.message))
            case .success(let received): answer = received
            }
            guard data.scope == scope else { return (nil, stale) }
            let read = await Task.detached(priority: .userInitiated) {
                LibraryIndexReading.read(answer, expectation: expectation, cache: cache)
            }.value
            guard data.scope == scope else { return (nil, stale) }
            switch read {
            case .preparing(let seconds) where asked < Self.preparingRetries:
                asked += 1
                try await data.pause(seconds)
            case .preparing(let seconds):
                negotiated = nil
                return (capabilities, .preparing(retryAfterSeconds: Int(clamping: seconds)))
            case .refused(let outcome), .unchecked(let outcome):
                negotiated = nil
                return (capabilities, outcome)
            case .joined(let outcome):
                return (capabilities, outcome)
            }
        }
    }

    private func negotiate(_ data: LiveClientData, _ scope: LibraryScope) async throws -> IndexCapabilitiesRead {
        if let negotiated, negotiated.scope == scope, clock.now - negotiated.at < Self.capabilitiesLifetime {
            return .read(negotiated.value)
        }
        negotiated = nil
        let request = NativeRequest(.get, path: Self.capabilitiesPath, accept: .json, evidence: [.reachability])
        switch try await ClientCoreReads.exchange(data.send, request) {
        case .failure(let failure):
            return .refused(.failure(failure.message))
        case .success(let answer):
            let read = IndexCapabilitiesWire.decode(answer)
            if case .read(let capabilities) = read, data.scope == scope { negotiated = (scope, capabilities, clock.now) }
            return read
        }
    }
}

// MARK: Capabilities

/// The index capabilities, or what Browse shows instead.
enum IndexCapabilitiesRead: Sendable {
    case read(LibraryIndexCapabilities)
    case refused(LibraryQueryOutcome)
}

/// `CatalogIndicesCapabilities` as Android's `LibraryIndexCapabilities` reads
/// it: `schema_version` required, the rest defaulted when absent, sorts and
/// filter modes kept as strings (an unknown one is left out by the
/// capabilities' own rules, never a failure of the read).
enum IndexCapabilitiesWire {
    private struct Envelope: Decodable {
        let status: String
        let data: Wire
    }

    private struct Wire: Decodable {
        let schema_version: Int
        let all_libraries_v1: Bool?
        let library_scoped_indices_v1: Bool?
        let supported_sorts: [String]?
        let supported_filter_modes: [String]?
        let max_members: Int?
    }

    static func decode(_ answer: ClientCoreAnswer) -> IndexCapabilitiesRead {
        switch answer.status {
        case 404, 501:
            return .refused(.unsupported(LiveLibraryIndex.unsupportedServer))
        case 200..<300:
            break
        case 429, 503:
            let busy = ResponseError.Busy(retryAfterSeconds: answer.retryAfter.flatMap(delaySeconds))
            return .refused(.failure(ClientCoreReadFailure.response(busy).message))
        default:
            return .refused(.failure("Library index request returned HTTP \(answer.status)"))
        }
        guard answer.body.count <= LiveLibraryIndex.capabilitiesMaxBytes,
              let envelope = try? JSONDecoder().decode(Envelope.self, from: answer.body),
              envelope.status == "success" else {
            return .refused(.failure("Library index response was not understood"))
        }
        let wire = envelope.data
        return .read(LibraryIndexCapabilities(
            schemaVersion: wire.schema_version, allLibrariesV1: wire.all_libraries_v1 ?? false,
            libraryScopedIndicesV1: wire.library_scoped_indices_v1 ?? false, supportedSorts: wire.supported_sorts ?? [],
            supportedFilterModes: wire.supported_filter_modes ?? [], maxMembers: wire.max_members ?? 0))
    }

    /// A `Retry-After` of delay-seconds as client-core reads it
    /// (`response::delay_seconds`): spaces and tabs trimmed, digits only,
    /// clamped to 1...86,400 (a number too large for 64 bits is the maximum).
    /// An HTTP date is not read.
    static func delaySeconds(_ header: String) -> UInt64? {
        let digits = header.trimmingCharacters(in: CharacterSet(charactersIn: " \t"))
        guard !digits.isEmpty, digits.utf8.allSatisfy({ (0x30...0x39).contains($0) }) else { return nil }
        return min(max(UInt64(digits) ?? .max, 1), 86_400)
    }
}

// MARK: Request

/// One library's index request (Android `LibraryCatalogRequest.create`).
struct IndexRequest: Sendable {
    let requestID: String
    let library: String
    let kind: CatalogMediaKind
    /// Canonical.
    let query: LibraryBrowseQuery

    /// The route value the request and its normalized query name.
    var mediaType: String { kind == .movie ? "movie" : "series" }

    /// Genre names in Rust's string order (UTF-8 bytes), as Android sends them.
    var genres: [String] { query.genres.sorted { $0.utf8.lexicographicallyPrecedes($1.utf8) } }

    /// A query that only picks the kind matches the library's whole partition.
    var narrowsMembership: Bool { query.requiredFilterModes.count > 1 }

    /// `AllLibraryIndicesRequest` with explicit nulls, as Android encodes it.
    func body() throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return try encoder.encode(IndexRequestBody(request: self))
    }

    /// The `normalized_query` the server answers this request with (Android
    /// `LibraryBrowseQuery.normalizedQuery`).
    var normalizedQuery: JSONValue {
        func range(_ value: BrowseScalarRange?) -> JSONValue {
            guard let value else { return .null }
            return .object(["min": .number(Double(value.min)), "max": .number(Double(value.max))])
        }
        var search = JSONValue.null
        if let text = query.search {
            search = .object(["text": .string(text), "fields": .array([.string("title"), .string("overview")]),
                              "fuzzy": .bool(false)])
        }
        var watch = JSONValue.null
        if let status = query.watchStatus { watch = IndexWatchStatus(status).normalized }
        return .object([
            "expression": .null,
            "search": search,
            "filters": .object([
                "media_type": .string(mediaType),
                "library_ids": .array([.string(library)]),
                "genres": .array(genres.map(JSONValue.string)),
                "year_range": range(query.yearRange),
                "rating_range": range(query.ratingRange),
                "resolution_range": range(query.resolutionRange),
                "watch_status": watch,
            ]),
            "sort": .object(["primary": .string(query.sort.rawValue), "order": .string(query.direction.rawValue),
                             "secondary": .null]),
        ])
    }
}

private struct IndexRequestBody: Encodable {
    let request: IndexRequest

    private enum Keys: String, CodingKey {
        case schema_version, request_id, library_id, filters, expected
    }

    private enum FilterKeys: String, CodingKey {
        case media_type, genres, year_range, rating_range, resolution_range, watch_status, search, sort, order
    }

    func encode(to encoder: any Encoder) throws {
        let query = request.query
        var root = encoder.container(keyedBy: Keys.self)
        try root.encode(1, forKey: .schema_version)
        try root.encode(request.requestID, forKey: .request_id)
        try root.encode(request.library, forKey: .library_id)
        var filters = root.nestedContainer(keyedBy: FilterKeys.self, forKey: .filters)
        try filters.encode(request.mediaType, forKey: .media_type)
        try filters.encode(request.genres, forKey: .genres)
        func put<Value: Encodable>(_ value: Value?, _ key: FilterKeys) throws {
            if let value { try filters.encode(value, forKey: key) } else { try filters.encodeNil(forKey: key) }
        }
        try put(query.yearRange, .year_range)
        try put(query.ratingRange, .rating_range)
        try put(query.resolutionRange, .resolution_range)
        try put(query.watchStatus.map(IndexWatchStatus.init), .watch_status)
        try put(query.search, .search)
        try filters.encode(query.sort.rawValue, forKey: .sort)
        try filters.encode(query.direction.rawValue, forKey: .order)
        try root.encodeNil(forKey: .expected)
    }
}

/// The server's `WatchStatusFilter`: an externally tagged Rust enum.
private struct IndexWatchStatus: Encodable {
    let status: BrowseWatchStatus

    init(_ status: BrowseWatchStatus) {
        self.status = status
    }

    private enum Outer: String, CodingKey { case RecentlyWatched }
    private enum Inner: String, CodingKey { case days }

    func encode(to encoder: any Encoder) throws {
        switch status {
        case .unwatched, .inProgress, .completed:
            var container = encoder.singleValueContainer()
            try container.encode(name)
        case .recentlyWatched(let days):
            var outer = encoder.container(keyedBy: Outer.self)
            var inner = outer.nestedContainer(keyedBy: Inner.self, forKey: .RecentlyWatched)
            try inner.encode(days, forKey: .days)
        }
    }

    private var name: String {
        switch status {
        case .unwatched: "Unwatched"
        case .inProgress: "InProgress"
        case .completed: "Completed"
        case .recentlyWatched: "RecentlyWatched"
        }
    }

    var normalized: JSONValue {
        if case .recentlyWatched(let days) = status {
            return .object(["RecentlyWatched": .object(["days": .number(Double(days))])])
        }
        return .string(name)
    }
}

/// A JSON value compared structurally: objects by keys, never by order, and a
/// boolean never equals a number (Android compares `JsonObject`s).
enum JSONValue: Decodable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSONValue].self))
        }
    }
}

// MARK: Reading

/// What the caller checks against its request and session.
struct IndexExpectation: Sendable {
    let request: IndexRequest
    let grant: ContentGrant
    let permitted: Set<String>
    /// The advertised maximum, at most `LiveLibraryIndex.maxMembers`.
    let maximum: Int

    /// Android `LibraryCatalogResponse.validate`, but for what the handle
    /// already checked (schema, completeness, nil ids, partitions in order,
    /// unique media, `matched` within `total`).
    func admits(_ summary: CatalogIndexSummary, _ items: [CatalogIndexItem]) -> Bool {
        let stamp = summary.stamp
        guard summary.requestId == request.requestID, permitted.contains(request.library),
              ClientCoreReads.canonical(stamp.accountId) == grant.accountID,
              ClientCoreReads.canonical(stamp.serverId) == grant.serverID,
              stamp.policyRevision == grant.policyRevision, stamp.corpusRevision == grant.corpusRevision,
              Int(summary.total) == items.count, items.count <= maximum,
              items.allSatisfy({ $0.kind == request.kind && $0.libraryId == request.library }) else { return false }
        let (own, other) = request.kind == .movie ? (summary.movies, summary.series) : (summary.series, summary.movies)
        guard other.total == 0, other.matched == 0, own.matched == UInt64(items.count) else { return false }
        return request.narrowsMembership || own.total == UInt64(items.count)
    }

    /// The answer's `normalized_query` is the one the request implies (Android
    /// requires it on every library read, an empty library's included).
    func echoesItsQuery(_ body: Data) -> Bool {
        struct Envelope: Decodable {
            struct Payload: Decodable { let normalized_query: JSONValue? }
            let data: Payload
        }
        guard let echoed = (try? JSONDecoder().decode(Envelope.self, from: body))?.data.normalized_query else { return false }
        return echoed == request.normalizedQuery
    }
}

/// The library sync cache's view of the requested library, read before the index.
enum IndexCache: Sendable {
    case movies(MovieLibraryAccessor?)
    case series(SeriesLibraryAccessor?)

    @MainActor
    static func load(_ request: IndexRequest, data: LiveClientData, scope: LibraryScope) async -> IndexCache {
        switch request.kind {
        case .movie:
            let cached = await data.repository.movies(scope, library: request.library)
            return .movies(cached)
        case .series:
            let cached = await data.repository.series(scope, library: request.library)
            return .series(cached)
        }
    }
}

/// One answer's decode, checks and join, off the main actor. The handle stays
/// here; only its windows' keys and the cards leave.
enum LibraryIndexReading {
    enum Read: Sendable {
        /// The server's exact `preparing` answer: ask again after the wait.
        case preparing(UInt64)
        /// A refusal the endpoint documents, or any other.
        case refused(LibraryQueryOutcome)
        /// It decoded, but the caller's checks refused it.
        case unchecked(LibraryQueryOutcome)
        /// Checked and joined to the cache: a page, or why the cache cannot show it.
        case joined(LibraryQueryOutcome)
    }

    static func read(_ answer: ClientCoreAnswer, expectation: IndexExpectation, cache: IndexCache) -> Read {
        let handle: CatalogIndexHandle
        do {
            handle = try CatalogIndexHandle.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        } catch ResponseError.Preparing(let seconds) {
            return .preparing(seconds)
        } catch let error as ResponseError {
            return .refused(refusal(error))
        } catch {
            return .refused(.failure(ClientCoreReadFailure.response(.Malformed).message))
        }
        let summary = handle.summary()
        var items: [CatalogIndexItem] = []
        items.reserveCapacity(Int(summary.total))
        while items.count < Int(summary.total) {
            let window = handle.window(offset: UInt32(items.count), limit: 256)
            guard !window.items.isEmpty else { break }
            items += window.items
        }
        guard expectation.admits(summary, items), expectation.echoesItsQuery(answer.body) else {
            return .unchecked(.failure(LiveLibraryIndex.mismatch))
        }
        let counts = expectation.request.kind == .movie ? summary.movies : summary.series
        return .joined(join(items, expectation.request, counts: counts, cache: cache))
    }

    /// The endpoint's refusals (`CatalogIndexHandle.decode`'s documentation).
    static func refusal(_ error: ResponseError) -> LibraryQueryOutcome {
        switch error {
        case .NotFound(nil):
            return .unsupported(LiveLibraryIndex.unsupportedServer)
        case .NotFound("index_scope_unavailable"):
            return .failure("This library is not available to this account.")
        case .Conflict("index_upgrade_required"):
            return .unsupported("This server needs a newer Ferrex app to sort and filter libraries.")
        case .Conflict("index_account_changed"), .Conflict("catalog_authority_changed"):
            return .failure("Your library access changed. Retry once the session has reconnected.")
        case .Conflict("index_changed"), .Conflict("catalog_index_changed"),
             .Conflict("catalog_index_changed_or_timeout"), .Conflict("catalog_index_timeout"):
            return .failure("The library changed while it was read. Retry the selected library.")
        default:
            return .failure(ClientCoreReadFailure.response(error).message)
        }
    }

    /// One card per position of the server's order (Android `movieIndexCard`
    /// and `seriesIndexCard`): the cache's card when it holds the key for this
    /// library, else one that says the item is not cached yet. When none of
    /// the keys is cached the page has the counts and no cards, which Browse
    /// shows as the library's status with Retry sync, unless the cache is a
    /// movie cache that repeats an identity: a sync does not change that, so
    /// its positions are all shown as not cached.
    static func join(_ items: [CatalogIndexItem], _ request: IndexRequest, counts: CatalogIndexCount,
                     cache: IndexCache) -> LibraryQueryOutcome {
        let cached: [BrowseCard?]
        var ambiguous = false
        switch cache {
        case .movies(let accessor):
            // The archive is a fast path only when every cached identity is distinct.
            ambiguous = accessor.map { $0.distinctMovieCount != $0.movieCount } ?? false
            let usable = ambiguous ? nil : accessor
            cached = items.map { item in
                usable?.movieById(item.mediaId).flatMap { movie in
                    movie.libraryId.canonical == request.library ? IndexCards.movie(movie) : nil
                }
            }
        case .series(let accessor):
            cached = items.map { item in
                accessor?.seriesById(item.mediaId).flatMap { series in
                    series.libraryId.canonical == request.library ? IndexCards.series(series) : nil
                }
            }
        }
        var cards: [BrowseCard] = []
        if ambiguous || cached.contains(where: { $0 != nil }) {
            cards.reserveCapacity(items.count)
            for (item, card) in zip(items, cached) { cards.append(card ?? IndexCards.uncached(item, request)) }
        }
        return .success(LibraryQueryPage(query: request.query,
                                         counts: LibraryIndexCounts(total: Int(clamping: counts.total),
                                                                    matched: Int(clamping: counts.matched)),
                                         cards: cards))
    }
}

/// Grid cards from cached references (Android `LibraryBrowseModels.movieCard`
/// and `seriesCard`): the facts already in the cache, nothing fetched per card.
enum IndexCards {
    static func movie(_ value: ferrex_media_MovieReference) -> BrowseCard? {
        let id = value.id.canonical, library = value.libraryId.canonical
        guard let media = BrowseID(id), let owner = BrowseID(library) else { return nil }
        let details = value.details
        let year = year(details?.releaseDate)
        let runtime = positive(details?.runtime)
        return BrowseCard(
            key: "movie:\(library):\(id)", title: LibraryWire.text(value.titleSegmentArray) ?? "",
            subtitle: subtitle([year, runtime.map { "\($0) min" }], fallback: "Movie"),
            route: BrowseDetailRoute(kind: .movie, media: media, library: owner),
            poster: details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) },
            backdrop: details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) },
            facts: BrowseCardFacts(year: year, runtimeMinutes: runtime,
                                   genres: details.map { info in info.genres.compactMap { clean($0.name) } } ?? [],
                                   synopsis: clean(details?.overview)))
    }

    static func series(_ value: ferrex_media_SeriesReference) -> BrowseCard? {
        let id = value.id.canonical, library = value.libraryId.canonical
        guard let media = BrowseID(id), let owner = BrowseID(library) else { return nil }
        let details = value.details
        let year = year(details?.firstAirDate)
        let episodes = positive(details?.availableEpisodes)
        return BrowseCard(
            key: "series:\(library):\(id)", title: LibraryWire.text(value.titleSegmentArray) ?? "",
            subtitle: subtitle([year, episodes.map { "\($0) episode(s)" }], fallback: "Series"),
            route: BrowseDetailRoute(kind: .series, media: media, library: owner),
            poster: details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) },
            backdrop: details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) },
            facts: BrowseCardFacts(year: year,
                                   genres: details.map { info in info.genres.compactMap { clean($0.name) } } ?? [],
                                   synopsis: clean(details?.overview)))
    }

    /// A position the cache does not hold for this library (Android's
    /// "Loading movie…" card, which its card summaries fill; iOS reads none,
    /// so it says the item is not cached yet). It opens the item's detail
    /// page, which reads the item on its own.
    static func uncached(_ item: CatalogIndexItem, _ request: IndexRequest) -> BrowseCard {
        let kind: BrowseMediaKind = request.kind == .movie ? .movie : .series
        let route = BrowseID(item.mediaId).flatMap { media in
            BrowseID(request.library).map { BrowseDetailRoute(kind: kind, media: media, library: $0) }
        }
        return BrowseCard(key: "\(request.mediaType):\(request.library):\(item.mediaId)", title: "Not cached yet",
                          subtitle: request.kind == .movie ? "Movie" : "Series", route: route)
    }

    private static func subtitle(_ parts: [String?], fallback: String) -> String {
        let shown = parts.compactMap { $0 }
        return shown.isEmpty ? fallback : shown.joined(separator: " • ")
    }

    private static func year(_ date: String?) -> String? {
        guard let date = clean(date), date.count >= 4 else { return nil }
        return String(date.prefix(4))
    }

    private static func clean(_ text: String?) -> String? {
        guard let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }

    private static func positive<Value: BinaryInteger>(_ value: Value?) -> Int? {
        guard let value, value > 0 else { return nil }
        return Int(exactly: value)
    }
}
