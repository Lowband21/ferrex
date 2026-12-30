import Foundation
import FerrexFoundation
import FerrexConnectFfi

/// Library Browse orders from the server's prepared catalog index (LIB-04), as
/// Android's `LibraryIndexController.load` reads one library, with
/// ferrex-client-core reading the wire:
///
/// - `GET api/v1/libraries/indices/capabilities` says which sorts and filters
///   the server prepares, read by client-core
///   (`decodeCatalogIndexCapabilities`, as Android's
///   `LibraryIndexCapabilities` reads it). Any 404, and a 501, mean no index
///   service, as Android's transport reads them. The capabilities are kept for
///   the bound scope for five minutes and dropped after any failed read, as
///   Android keeps them; Browse is offered their sorts and filters only when
///   the server prepares a library's index.
/// - `POST api/v1/libraries/indices/all` for one library and kind with the
///   canonical query, built by client-core (`CatalogIndexRequest`) only when
///   the capabilities offer the query. Its answer is decoded against that
///   request (`CatalogIndexHandle.decodeAnswer`), which checks what Android's
///   `LibraryCatalogResponse.validate` checks against the request: the
///   request id, at most the advertised maximum, every key of the requested
///   kind and library, the other partition empty, a query that does not
///   narrow membership matching the library's whole partition, and the
///   normalized query the server echoes. An answer that fails those checks is
///   a `Mismatch`, which Browse reports apart from one it cannot read. A
///   `preparing` refusal is asked again, unchanged, after its wait, at most
///   `preparingRetries` times.
/// - Then the check that needs the session, which client-core leaves to its
///   caller: the stamp's account, server, policy and corpus are the grant's.
///   That the library is one the grant may read, `LiveLibraryCatalog` checks
///   before the read.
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
    nonisolated static let capabilitiesLifetime: Duration = .seconds(300)
    /// `preparing` answers asked again before Browse says the library is preparing.
    nonisolated static let preparingRetries = 3

    nonisolated static let unsupportedServer = "This server does not support library sorting and filters"
    nonisolated static let unsupportedQuery = "This server cannot apply the complete library query"
    nonisolated static let mismatch = "Library index query, identity, scope or completeness did not match"
    nonisolated static let invalidQuery = "Library query bounds are invalid; request not submitted"

    private var negotiated: (binding: LibraryRepository.Binding, value: CatalogIndexCapabilities, at: ContinuousClock.Instant)?
    private let clock = ContinuousClock()

    /// The server's order for `query` in `library`, with what the
    /// capabilities offer Browse (when they were read).
    func read(_ query: LibraryBrowseQuery, in library: BrowseLibrary, data: LiveClientData,
              binding: LibraryRepository.Binding, timing: PlaybackDiagnostics.Span?) async
        -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) {
        // The session owns the read even when the view's task is cancelled.
        // End its timing here so leaving the screen cannot relabel a completed page.
        let work = Task { @MainActor () -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) in
            do {
                let result = try await self.fetch(query, in: library, data: data, binding: binding)
                let outcome: PlaybackDiagnostic.Outcome = switch result.outcome {
                case .success: .completed
                case .unsupported: .unsupported
                case .preparing, .incomplete: .pending
                case .failure: .failed
                }
                timing?.finish(data.readBinding == binding ? outcome : .cancelled)
                return result
            } catch {
                timing?.finish(error is CancellationError || data.readBinding != binding ? .cancelled : .failed)
                return (nil, .failure("The library read stopped. Retry."))
            }
        }
        return await work.value
    }

    private func fetch(_ query: LibraryBrowseQuery, in library: BrowseLibrary, data: LiveClientData,
                       binding: LibraryRepository.Binding) async throws
        -> (capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome) {
        let scope = binding.scope
        let stale = LibraryQueryOutcome.failure(ClientCoreReadFailure.transport(.stale).message)
        guard data.readBinding == binding else { return (nil, stale) }
        let session = data.featureSession
        guard let canonical = query.canonical(), let wanted = canonical.catalogIndexQuery else {
            return (nil, .failure(Self.invalidQuery))
        }
        let offered: CatalogIndexCapabilities
        switch try await negotiate(data, binding) {
        case .read(let value): offered = value
        case .refused(let outcome): return (nil, outcome)
        }
        guard data.readBinding == binding else { return (nil, stale) }
        let capabilities = LibraryIndexCapabilities(offered)
        let target = IndexTarget(library: library.id.value, kind: library.kind == .movies ? .movie : .series,
                                 query: canonical)
        let request: CatalogIndexRequest
        do {
            request = try CatalogIndexRequest(requestId: data.makeRequestID(),
                                              scope: .library(libraryId: target.library, kind: target.kind),
                                              query: wanted, capabilities: offered, expected: nil)
        } catch CatalogIndexRequestError.Unsupported {
            negotiated = nil
            return (capabilities, .unsupported(Self.unsupportedQuery))
        } catch CatalogIndexRequestError.InvalidQuery {
            return (capabilities, .failure(Self.invalidQuery))
        } catch {
            return (capabilities, .failure(ClientCoreReadFailure.transport(.invalidPath).message))
        }
        guard let native = ClientCoreReads.post(request.path(), json: request.body(),
                                                evidence: [.reachability, .accessRefusal]) else {
            return (capabilities, .failure(ClientCoreReadFailure.transport(.invalidPath).message))
        }
        let authority = IndexAuthority(grant: scope.grant)
        // The cards come from the cache as it is now: the caller synced a movie library first.
        let cache = await IndexCache.load(target, data: data, scope: scope)
        var asked = 0
        while true {
            guard data.readBinding == binding else { return (nil, stale) }
            let answer: ClientCoreAnswer
            let response = try await ClientCoreReads.exchange(data.send, native)
            guard data.readBinding == binding else { return (nil, stale) }
            switch response {
            case .failure(let failure):
                negotiated = nil
                return (capabilities, .failure(failure.message))
            case .success(let received): answer = received
            }
            let read = await Task.detached(priority: .userInitiated) {
                LibraryIndexReading.read(answer, request: request, target: target, authority: authority,
                                         cache: cache, session: session)
            }.value
            guard data.readBinding == binding else { return (nil, stale) }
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

    private func negotiate(_ data: LiveClientData, _ binding: LibraryRepository.Binding) async throws -> IndexCapabilitiesRead {
        if let negotiated, negotiated.binding == binding, clock.now - negotiated.at < Self.capabilitiesLifetime {
            return .read(negotiated.value)
        }
        negotiated = nil
        let request = NativeRequest(.get, path: Self.capabilitiesPath, accept: .json, evidence: [.reachability])
        switch try await ClientCoreReads.exchange(data.send, request) {
        case .failure(let failure):
            return .refused(.failure(failure.message))
        case .success(let answer):
            let read = IndexCapabilitiesRead(answer)
            if case .read(let capabilities) = read, data.readBinding == binding { negotiated = (binding, capabilities, clock.now) }
            return read
        }
    }
}

// MARK: Capabilities

/// The index capabilities, or what Browse shows instead.
enum IndexCapabilitiesRead: Sendable {
    case read(CatalogIndexCapabilities)
    case refused(LibraryQueryOutcome)

    /// client-core's read of the answer. Any 404, and a 501 (client-core's
    /// `ServerFailure` 501), mean the server has no index service, as
    /// Android's transport reads both.
    init(_ answer: ClientCoreAnswer) {
        do {
            self = .read(try decodeCatalogIndexCapabilities(status: answer.status, retryAfter: answer.retryAfter,
                                                            body: answer.body))
        } catch ResponseError.NotFound, ResponseError.ServerFailure(501) {
            self = .refused(.unsupported(LiveLibraryIndex.unsupportedServer))
        } catch let error as ResponseError {
            self = .refused(.failure(ClientCoreReadFailure.response(error).message))
        } catch {
            self = .refused(.failure(ClientCoreReadFailure.response(.Malformed).message))
        }
    }
}

extension LibraryIndexCapabilities {
    /// What client-core's capabilities offer one library's Browse: their
    /// sorts and filters when the server prepares a library's index, else
    /// nothing (a server from before library-scoped indices offers only the
    /// all-libraries read, which Browse does not make).
    init(_ offered: CatalogIndexCapabilities) {
        self.init(sorts: offered.libraryReads ? offered.sorts.map(BrowseSortField.init) : [],
                  filters: offered.libraryReads ? offered.filterModes.map(BrowseFilterField.init) : [])
    }
}

extension BrowseSortField {
    init(_ sort: CatalogSort) {
        self = switch sort {
        case .title: .title
        case .dateAdded: .dateAdded
        case .createdAt: .createdAt
        case .releaseDate: .releaseDate
        case .lastWatched: .lastWatched
        case .rating: .rating
        case .runtime: .runtime
        case .popularity: .popularity
        case .bitrate: .bitrate
        case .fileSize: .fileSize
        case .contentRating: .contentRating
        case .resolution: .resolution
        }
    }

    var catalogSort: CatalogSort {
        switch self {
        case .title: .title
        case .dateAdded: .dateAdded
        case .createdAt: .createdAt
        case .releaseDate: .releaseDate
        case .lastWatched: .lastWatched
        case .rating: .rating
        case .runtime: .runtime
        case .popularity: .popularity
        case .bitrate: .bitrate
        case .fileSize: .fileSize
        case .contentRating: .contentRating
        case .resolution: .resolution
        }
    }
}

extension BrowseFilterField {
    init(_ mode: CatalogFilterMode) {
        self = switch mode {
        case .mediaType: .mediaType
        case .genresAny: .genres
        case .contentRatingsAny: .contentRatings
        case .yearRange: .year
        case .ratingRange: .rating
        case .resolutionRange: .resolution
        case .watchStatus: .watchStatus
        case .titleOverviewSearch: .search
        }
    }
}

// MARK: Request

extension LibraryBrowseQuery {
    /// The query as client-core's request takes it, which canonicalises it
    /// again; nil when a bound does not fit the wire's integers (never for a
    /// canonical query).
    var catalogIndexQuery: CatalogIndexQuery? {
        var fits = true
        func range(_ value: BrowseScalarRange?) -> CatalogRange? {
            guard let value else { return nil }
            guard let min = UInt16(exactly: value.min), let max = UInt16(exactly: value.max) else {
                fits = false
                return nil
            }
            return CatalogRange(min: min, max: max)
        }
        var watch: CatalogWatchStatus?
        switch watchStatus {
        case nil: watch = nil
        case .unwatched: watch = .unwatched
        case .inProgress: watch = .inProgress
        case .completed: watch = .completed
        case .recentlyWatched(let days):
            if let days = UInt32(exactly: days) { watch = .recentlyWatched(days: days) } else { fits = false }
        }
        let query = CatalogIndexQuery(sort: sort.catalogSort, order: direction == .ascending ? .ascending : .descending,
                                      genres: genres.sorted(), contentRatings: contentRatings.sorted(), yearRange: range(yearRange), ratingRange: range(ratingRange),
                                      resolutionRange: range(resolutionRange), watchStatus: watch, search: search)
        return fits ? query : nil
    }
}

/// The library and kind one read asks for, and the canonical query its page
/// answers.
struct IndexTarget: Sendable {
    let library: String
    let kind: CatalogMediaKind
    let query: LibraryBrowseQuery

    /// The route value a card key names.
    var mediaType: String { kind == .movie ? "movie" : "series" }
}

// MARK: Reading

/// What only the session can check of an answer client-core took
/// (`CatalogIndexHandle`'s documentation): the stamp's account, server,
/// policy and corpus are the grant's.
struct IndexAuthority: Sendable {
    let grant: ContentGrant

    func admits(_ stamp: CatalogIndexStamp) -> Bool {
        ClientCoreReads.canonical(stamp.accountId) == grant.accountID
            && ClientCoreReads.canonical(stamp.serverId) == grant.serverID
            && stamp.policyRevision == grant.policyRevision && stamp.corpusRevision == grant.corpusRevision
    }
}

/// The library sync cache's view of the requested library, read before the index.
enum IndexCache: Sendable {
    case movies(MovieLibraryAccessor?)
    case series(SeriesLibraryAccessor?)

    @MainActor
    static func load(_ target: IndexTarget, data: LiveClientData, scope: LibraryScope) async -> IndexCache {
        switch target.kind {
        case .movie:
            let cached = await data.repository.movies(scope, library: target.library)
            return .movies(cached)
        case .series:
            let cached = await data.repository.series(scope, library: target.library)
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
        /// A valid index that does not answer the request, or the session.
        case unchecked(LibraryQueryOutcome)
        /// Checked and joined to the cache: a page, or why the cache cannot show it.
        case joined(LibraryQueryOutcome)
    }

    /// The answer to `request`, decoded and checked against it by client-core,
    /// then checked against the session and joined to the cache.
    static func read(_ answer: ClientCoreAnswer, request: CatalogIndexRequest, target: IndexTarget,
                     authority: IndexAuthority, cache: IndexCache, session: FeatureSession? = nil) -> Read {
        let handle: CatalogIndexHandle
        do {
            handle = try CatalogIndexHandle.decodeAnswer(request: request, status: answer.status,
                                                         retryAfter: answer.retryAfter, body: answer.body)
        } catch CatalogIndexAnswerError.Unusable(.Preparing(let seconds)) {
            return .preparing(seconds)
        } catch CatalogIndexAnswerError.Unusable(let error) {
            return .refused(refusal(error))
        } catch CatalogIndexAnswerError.Mismatch {
            return .unchecked(.failure(LiveLibraryIndex.mismatch))
        } catch {
            return .refused(.failure(ClientCoreReadFailure.response(.Malformed).message))
        }
        let summary = handle.summary()
        guard authority.admits(summary.stamp) else {
            return .unchecked(.failure(LiveLibraryIndex.mismatch))
        }
        var items: [CatalogIndexItem] = []
        var sorts: [CatalogCardSort] = []
        items.reserveCapacity(Int(summary.total))
        while items.count < Int(summary.total) {
            let window = handle.window(offset: UInt32(items.count), limit: 256)
            guard !window.items.isEmpty else { break }
            sorts += handle.cardSorts(offset: window.offset, limit: 256)
            items += window.items
        }
        let counts = target.kind == .movie ? summary.movies : summary.series
        let outcome = join(items, target, counts: counts, cache: cache, sorts: sorts)
        guard case .success(var page) = outcome else { return .joined(outcome) }
        if !page.cards.isEmpty {
            page.groupIndex = LibraryGroupIndex(requestID: summary.requestId, field: target.query.sort,
                starts: handle.sortGroups().map { (Int($0.start), $0.label) }, cards: page.cards)
        }
        if let session, let capture = collectionCapture(index: handle) {
            page.saveSource = SavedQuerySource(requestID: request.requestId(), session: session, capture: capture)
        }
        return .joined(.success(page))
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
    static func join(_ items: [CatalogIndexItem], _ target: IndexTarget, counts: CatalogIndexCount,
                     cache: IndexCache, sorts: [CatalogCardSort] = []) -> LibraryQueryOutcome {
        let cached: [BrowseCard?]
        var ambiguous = false
        switch cache {
        case .movies(let accessor):
            // The archive is a fast path only when every cached identity is distinct.
            ambiguous = accessor.map { $0.distinctMovieCount != $0.movieCount } ?? false
            let usable = ambiguous ? nil : accessor
            cached = items.map { item in
                usable?.movieById(item.mediaId).flatMap { movie in
                    movie.libraryId.canonical == target.library ? IndexCards.movie(movie) : nil
                }
            }
        case .series(let accessor):
            cached = items.map { item in
                accessor?.seriesById(item.mediaId).flatMap { series in
                    guard series.libraryId.canonical == target.library else { return nil }
                    return IndexCards.series(series, video: accessor?.video(for: series))
                }
            }
        }
        var cards: [BrowseCard] = []
        if ambiguous || cached.contains(where: { $0 != nil }) {
            cards.reserveCapacity(items.count)
            for (position, item) in items.enumerated() {
                var card = cached[position] ?? IndexCards.uncached(item, target)
                // Never let a missing reference move another title's value.
                if sorts.count == items.count { card.libraryMetadata?.sort = sorts[position] }
                cards.append(card)
            }
        }
        return .success(LibraryQueryPage(query: target.query,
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
        var card = BrowseCard(
            key: "movie:\(library):\(id)", title: LibraryWire.text(value.titleSegmentArray) ?? "",
            subtitle: subtitle([year, runtime.map { "\($0) min" }], fallback: "Movie"),
            route: BrowseDetailRoute(kind: .movie, media: media, library: owner),
            poster: details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) },
            backdrop: details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) },
            facts: BrowseCardFacts(year: year, runtimeMinutes: runtime,
                                   genres: details.map { info in info.genres.compactMap { clean($0.name) } } ?? [],
                                   synopsis: clean(details?.overview)))
        let file = value.file
        let video = file?.metadata
        card.libraryMetadata = LibraryCardMetadata(facts: CatalogCardFacts(
            series: false, year: year.flatMap(Int32.init), availableSeasons: nil, numberOfSeasons: nil,
            runtimeMinutes: runtime.flatMap(UInt32.init(exactly:)), ratingTenths: score(details?.voteAverage),
            contentRating: clean(details?.contentRating), resolution: video?.height,
            fileSize: file?.size, bitrate: video?.bitrate))
        return card
    }

    static func series(_ value: ferrex_media_SeriesReference, video: SeriesVideo?) -> BrowseCard? {
        let id = value.id.canonical, library = value.libraryId.canonical
        guard let media = BrowseID(id), let owner = BrowseID(library) else { return nil }
        let details = value.details
        let year = year(details?.firstAirDate)
        let episodes = positive(details?.availableEpisodes)
        var card = BrowseCard(
            key: "series:\(library):\(id)", title: LibraryWire.text(value.titleSegmentArray) ?? "",
            subtitle: subtitle([year, episodes.map { "\($0) episode(s)" }], fallback: "Series"),
            route: BrowseDetailRoute(kind: .series, media: media, library: owner),
            poster: details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) },
            backdrop: details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) },
            facts: BrowseCardFacts(year: year,
                                   genres: details.map { info in info.genres.compactMap { clean($0.name) } } ?? [],
                                   synopsis: clean(details?.overview)))
        card.libraryMetadata = LibraryCardMetadata(facts: CatalogCardFacts(
            series: true, year: year.flatMap(Int32.init),
            availableSeasons: details.flatMap { $0.availableSeasons > 0 ? $0.availableSeasons : nil },
            numberOfSeasons: details?.numberOfSeasons, runtimeMinutes: nil,
            ratingTenths: score(details?.voteAverage), contentRating: clean(details?.contentRating),
            resolution: video?.resolution, fileSize: video?.fileSize, bitrate: video?.bitrate))
        return card
    }

    // These cache scalars read as zero when the FlatBuffer omitted them.
    private static func score(_ value: Float?) -> UInt8? {
        guard let value, value > 0, value <= 10 else { return nil }
        return UInt8((value * 10).rounded())
    }

    /// A position the cache does not hold for this library (Android's
    /// "Loading movie…" card, which its card summaries fill; iOS reads none,
    /// so it says the item is not cached yet). It opens the item's detail
    /// page, which reads the item on its own.
    static func uncached(_ item: CatalogIndexItem, _ target: IndexTarget) -> BrowseCard {
        let kind: BrowseMediaKind = target.kind == .movie ? .movie : .series
        let route = BrowseID(item.mediaId).flatMap { media in
            BrowseID(target.library).map { BrowseDetailRoute(kind: kind, media: media, library: $0) }
        }
        return BrowseCard(key: "\(target.mediaType):\(target.library):\(item.mediaId)", title: "Not cached yet",
                          subtitle: target.kind == .movie ? "Movie" : "Series", route: route)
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
