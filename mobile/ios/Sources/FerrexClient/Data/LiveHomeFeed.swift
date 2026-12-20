import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// The server's Home for the bound account (HOME-01, -02, -04, -11), decoded by
/// ferrex-client-core and read as Android's `HomeController.refreshBound` reads it:
///
/// - `GET api/v1/native-capabilities` chooses the read (`decodeHomeCapabilities`).
///   Capabilities of another server than the grant's, or without a Home this
///   client reads, make Home unsupported.
/// - The chosen read's answer is decoded against that read (`HomeHandle`), which
///   checks the rows themselves. This checks what the handle leaves to its
///   caller: the answer names the grant's server, policy and corpus revisions.
/// - Rows cross in windows of at most 256 items and keep the server's order,
///   states and membership.
/// - The Home projection has no library. Use only unambiguous, permitted
///   cache matches. Never start sync or hold Home for the library list.
///   Subsequent publications update the retained cards independently.
/// - Missing visible targets go to the shared batch resolver under the
///   original read's FeatureSession. Detail owns single-bundle hydration.
/// - A refusal or a mismatch is a failure Home shows with Retry; nothing is
///   retried on its own.
/// - The read is the session's, not the view's: leaving Home cancels the
///   view's task, and a read cancelled with it would end as an error that
///   nothing reads again. A session change still ends it (the seam answers
///   stale, and every await re-checks the scope).
@MainActor
final class LiveHomeFeed: HomeUpdateSource, HomeTargetSource {
    static let capabilitiesPath = "api/v1/native-capabilities"

    private weak var data: LiveClientData?
    private var access: HomeAccess?
    typealias Lookup = @MainActor (LiveClientData, [ContentId], FeatureSession) async throws -> [ContentId: ContentRoute]
    private let lookup: Lookup

    init(data: LiveClientData, lookup: @escaping Lookup = { data, items, session in
        try await data.resolve(items, in: session)
    }) {
        self.data = data
        self.lookup = lookup
    }

    var homeAuthority: Authority? {
        guard let access, data?.homeAccess == access else { return nil }
        return access.session.scope.authority
    }

    func observeHome(_ receive: @escaping @MainActor (HomeChange) -> Void) {
        // The session can become ready between creating the feed and
        // attaching a Browse store. Subscribe to the current interval too.
        access = data?.homeAccess
        data?.homeSessionDidChange = { [weak self] in
            guard let self, self.access != self.data?.homeAccess else { return }
            self.access = self.data?.homeAccess
            receive(.access)
        }
        data?.repository.catalogDidChange = { [weak self] state, complete in
            guard let self else { return }
            guard let state else {
                self.access = self.data?.homeAccess
                receive(.access)
                return
            }
            guard let access = self.access, self.data?.permitsHome(access) == true,
                  access.session.scope == state.scope else { return }
            let publication = HomePlacement(state, access.session.scope)
            let changed = complete || state.movieAccessor != nil || state.seriesAccessor != nil
            receive(.catalog(HomeCatalogUpdate(libraries: publication.libraries,
                                               selected: changed ? state.selectedLibraryId : nil, complete: complete,
                                               match: publication.place)))
        }
    }

    func home() async -> HomeFeedOutcome {
        guard let data, let access = data.homeAccess else { return .failure("Sign in to load Home.") }
        self.access = access
        guard !data.repository.state.libraryAccessRefused else {
            return .refused(ClientCoreReadFailure.response(.Forbidden).message)
        }
        // This work belongs to the session. The view leaving Home does not
        // cancel the shared read or turn a completed read into a cancellation.
        let work = Task { @MainActor () throws -> HomeFeedOutcome in
            // The session can end before this work first runs. A departing
            // view alone still leaves the session's shared read intact.
            guard data.permitsHome(access) else { return .failure(ClientCoreReadFailure.transport(.stale).message) }
            let probe = PlaybackDiagnostics.shared.begin(.home, classifyUse: true)
            do {
                let result = try await self.read(data, access)
                guard data.permitsHome(access) else {
                    probe?.finish(.cancelled)
                    return .failure(ClientCoreReadFailure.transport(.stale).message)
                }
                switch result {
                case .ready: probe?.finish()
                case .unsupported: probe?.finish(.unsupported)
                case .refused, .failure: probe?.finish(.failed)
                }
                return result
            } catch {
                probe?.finish(error is CancellationError || !data.permitsHome(access) ? .cancelled : .failed)
                throw error
            }
        }
        do {
            return try await work.value
        } catch let failure as NativeRequestError {
            return ClientCoreReadFailure.transport(failure).homeOutcome
        } catch {
            return .failure("The Home read stopped. Retry.")
        }
    }

    func resolveTargets(_ targets: [HomeTarget]) async throws -> [BrowseDetailRoute?] {
        guard let data, let access, data.homeAccess == access else { throw CancellationError() }
        let session = access.session
        try Task.checkCancellation()
        guard !data.repository.state.libraryAccessRefused else {
            throw HomeAccessRefusal(message: ClientCoreReadFailure.response(.Forbidden).message)
        }
        let ids = targets.map(\.contentID)
        let routes: [ContentId: ContentRoute]
        do {
            routes = try await lookup(data, ids, session)
        } catch {
            try Task.checkCancellation()
            guard self.access == access, data.permitsHome(access) else { throw CancellationError() }
            let failure: ClientCoreReadFailure
            switch error {
            case let response as ResponseError: failure = .response(response)
            case let transport as NativeRequestError: failure = .transport(transport)
            default: throw error
            }
            // An older server may lack the reference endpoint. Its 404
            // says nothing about access to the Home rows already on screen.
            guard failure.withdrawsHomeAccess else { throw error }
            throw HomeAccessRefusal(message: failure.message)
        }
        try Task.checkCancellation()
        try data.requireCurrent(session)
        guard self.access == access, data.permitsHome(access) else { throw CancellationError() }
        // Before the first list, rely on the shared answer and current grant.
        // Once a directory exists, it also has to confirm the library's kind.
        let state = data.repository.state
        let listed = state.hasLibraryList ? state.homeLibraries : nil
        return zip(targets, ids).map { target, id in
            guard let resolved = routes[id], resolved.item == id, let route = resolved.detailRoute,
                  session.scope.permits(route.library.value), target.matches(route),
                  listed?.contains(.owner(of: route)) != false else { return nil }
            return route
        }
    }

    private func read(_ data: LiveClientData, _ access: HomeAccess) async throws -> HomeFeedOutcome {
        let scope = access.session.scope
        let stale = HomeFeedOutcome.failure(ClientCoreReadFailure.transport(.stale).message)
        // Warm cards use the same verified grant as reference requests.
        try data.requireCurrent(access.session)
        let ask = NativeRequest(.get, path: Self.capabilitiesPath, accept: .json, evidence: [.reachability])
        var phase = PlaybackDiagnostics.shared.begin(.homeCapabilities)
        var outcome: PlaybackDiagnostic.Outcome = .failed
        defer { phase?.finish(data.permitsHome(access) ? outcome : .cancelled) }
        let capabilities: HomeCapabilities
        switch try await ClientCoreReads.exchange(data.send, ask).flatMap({ answer in
            ClientCoreReads.decoding {
                try decodeHomeCapabilities(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
        }) {
        case .failure(let failure): return failure.homeOutcome
        case .success(let decoded): capabilities = decoded
        }
        guard data.permitsHome(access) else { return stale }
        phase?.finish()
        phase = nil
        guard ClientCoreReads.canonical(capabilities.serverId) == scope.grant.serverID,
              let homeRead = capabilities.read else {
            return .unsupported
        }
        guard let request = ClientCoreReads.get(homeRead.path, evidence: [.reachability, .accessRefusal]) else {
            return .failure(ClientCoreReadFailure.response(.Malformed).message)
        }
        phase = PlaybackDiagnostics.shared.begin(.homeRows)
        let answer: ClientCoreAnswer
        switch try await ClientCoreReads.exchange(data.send, request) {
        case .failure(let failure): return failure.homeOutcome
        case .success(let received): answer = received
        }
        guard data.permitsHome(access) else { return stale }
        let grant = scope.grant
        let decoded = await Task.detached(priority: .userInitiated) {
            HomeDecoding.rows(read: homeRead, answer: answer, grant: grant)
        }.value
        guard data.permitsHome(access) else { return stale }
        let page: HomeDecoding.Page
        switch decoded {
        case .failure(let failure): return failure.homeOutcome
        case .success(let decodedRows): page = decodedRows
        }
        phase?.finish()
        phase = PlaybackDiagnostics.shared.begin(.homePlacement)
        var placement = await HomePlacement.load(data, access)
        guard data.permitsHome(access) else { return stale }
        var shown: [HomeFeedRow] = []
        for row in page.rows {
            guard var mapped = placement.row(row) else { return .failure(ClientCoreReadFailure.response(.Malformed).message) }
            if access.session.fullAccess {
                switch mapped.kind {
                case .channels: mapped.channels = page.shelf
                case .continueWatching: mapped.channels = page.recent
                case .collection: break
                }
            }
            shown.append(mapped)
        }
        var snapshot = HomeSnapshot(rows: shown)
        snapshot.unavailableTargets = placement.unavailable
        outcome = .completed
        return .ready(snapshot)
    }
}

/// The shared session changes on a new login. A cache clear can also
/// replace the repository binding during the same login. Retain both.
private struct HomeAccess: Equatable {
    let session: FeatureSession
    let binding: LibraryRepository.Binding
}

private extension LiveClientData {
    var homeAccess: HomeAccess? {
        guard let session = featureSession, let binding = readBinding, binding.scope == session.scope else { return nil }
        return HomeAccess(session: session, binding: binding)
    }

    func permitsHome(_ access: HomeAccess) -> Bool {
        homeAccess == access && !repository.state.libraryAccessRefused
    }
}

private extension ClientCoreReadFailure {
    /// Never reuse a retained grant after a refusal, even if the session
    /// owner has not yet published the updated binding.
    var withdrawsHomeAccess: Bool {
        switch self {
        case .mismatch, .transport(.stale), .transport(.notReady),
             .response(.Unauthorized), .response(.Forbidden), .response(.Conflict):
            true
        case .transport(.http(let status)): [401, 403, 409].contains(status)
        default: false
        }
    }

    var homeOutcome: HomeFeedOutcome {
        switch self {
        case .response(.NotFound), .transport(.http(404)): .refused(message)
        default: withdrawsHomeAccess ? .refused(message) : .failure(message)
        }
    }
}

/// Home's decode, off the main actor: the handle stays here and only its
/// windows' rows leave.
enum HomeDecoding {
    struct Page: Sendable {
        let rows: [HomeRow]
        var shelf = [HomeGuideCard]()
        var recent = [HomeGuideCard]()
    }

    static func rows(read: HomeRead, answer: ClientCoreAnswer, grant: ContentGrant)
        -> Result<Page, ClientCoreReadFailure> {
        let handle: HomeHandle
        switch ClientCoreReads.decoding({
            try HomeHandle.decode(read: read, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }) {
        case .failure(let failure): return .failure(failure)
        case .success(let decoded): handle = decoded
        }
        let summary = handle.summary()
        guard ClientCoreReads.canonical(summary.serverId) == grant.serverID,
              summary.policyRevision == grant.policyRevision, summary.corpusRevision == grant.corpusRevision else {
            return .failure(.mismatch)
        }
        var rows: [HomeRow] = []
        while rows.count < Int(summary.rowCount) {
            let window = handle.rows(offset: UInt32(rows.count), limit: .max)
            guard !window.rows.isEmpty else { break }
            rows += window.rows
        }
        guard rows.count == Int(summary.rowCount) else { return .failure(.response(.Malformed)) }
        var page = Page(rows: rows)
        // Channel metadata belongs to this accepted snapshot only. A saved
        // configuration can include hidden or unavailable channels and must
        // never be used as the visible membership.
        var slots = [String: HomeChannelPlacement]()
        var offset: UInt32 = 0
        while true {
            let batch = handle.channelPlacements(offset: offset, limit: 256)
            for slot in batch { slots[slot.channelId] = slot }
            if batch.count < 256 { break }
            offset += 256
        }
        let mediaCount = rows.first(where: { $0.rowType == .continueWatching })?.items.count ?? 0
        func cards(_ list: HomeChannelList, recent: Bool) -> [HomeGuideCard] {
            var values = [HomeGuideCard]()
            var offset: UInt32 = 0
            while true {
                let window = handle.channelIds(list: list, offset: offset, limit: 256)
                for id in window.channelIds {
                    guard let slot = slots[id] else {
                        // Older Home replies carry ordered membership alone.
                        // Keep every authorized ID and resolve the title only
                        // once the card enters the viewport.
                        if slots.isEmpty {
                            values.append(HomeGuideCard(id: id, title: "Channel", personal: false, poster: nil, backdrop: nil,
                                                        resumeIndex: recent ? mediaCount + values.count : nil))
                        }
                        continue
                    }
                    // Retain normalized crop coordinates and use the authorized image category.
                    let poster = slot.poster.flatMap { image -> BrowseImageKey? in
                        HomeGuideSlot.image(image, uploaded: .poster)
                    }
                    let backdrop = slot.backdrop.flatMap { image -> BrowseImageKey? in
                        HomeGuideSlot.image(image, uploaded: .backdrop)
                    }
                    values.append(HomeGuideCard(id: id, title: slot.title, personal: slot.personal, poster: poster,
                                                backdrop: backdrop, resumeIndex: recent ? slot.continueIndex.map(Int.init) : nil,
                                                slot: HomeGuideSlot(slot)))
                }
                guard window.hasMore && !window.channelIds.isEmpty else { return values }
                offset += UInt32(window.channelIds.count)
            }
        }
        page.shelf = cards(.row, recent: false)
        page.recent = cards(.resume, recent: true)
        return .success(page)
    }
}

private extension LibraryRepositoryState {
    /// Unknown and repeated library identities cannot validate an action.
    var homeLibraries: Set<HomeLibrary> {
        Set(Dictionary(grouping: libraries, by: \.id).compactMap { id, entries in
            guard entries.count == 1, let info = entries.first else { return nil }
            switch info.kind {
            case .movies: return HomeLibrary(id: id, kind: .movies)
            case .series: return HomeLibrary(id: id, kind: .series)
            case .unknown: return nil
            }
        })
    }
}

/// A cache hit must name its actual owner. An ID repeated inside one
/// library or found in two permitted libraries cannot pick a route by order.
@MainActor
struct HomePlacement {
    let libraries: Set<HomeLibrary>
    private var movies: [String: MovieLibraryAccessor] = [:]
    private var series: [String: SeriesLibraryAccessor] = [:]
    private(set) var unavailable = Set<HomeTarget>()

    /// A publication already contains its verified accessor. A progress
    /// update never causes Home to read another library from disk.
    init(_ state: LibraryRepositoryState, _ scope: LibraryScope) {
        libraries = state.homeLibraries
        guard state.scope == scope, let library = state.selectedLibraryId, scope.permits(library),
              let info = libraries.first(where: { $0.id == library }) else { return }
        switch info.kind {
        case .movies: movies[library] = state.movieAccessor
        case .series: series[library] = state.seriesAccessor
        }
    }

    fileprivate static func load(_ data: LiveClientData, _ access: HomeAccess) async -> HomePlacement {
        let scope = access.session.scope
        let repository = data.repository
        let state = repository.state
        var cache = HomePlacement(state, scope)
        guard state.scope == scope else { return cache }
        for library in cache.libraries where scope.permits(library.id) {
            guard data.permitsHome(access) else { break }
            switch library.kind {
            case .movies:
                if cache.movies[library.id] == nil {
                    cache.movies[library.id] = await repository.movies(scope, library: library.id)
                }
            case .series:
                if cache.series[library.id] == nil {
                    cache.series[library.id] = await repository.series(scope, library: library.id)
                }
            }
        }
        // A publication can race a disk read. Take the latest selected
        // accessor and discard libraries that left the list during the read.
        let current = HomePlacement(repository.state, scope)
        let listed = current.libraries
        cache.movies = cache.movies.filter { listed.contains(HomeLibrary(id: $0.key, kind: .movies)) }
        cache.series = cache.series.filter { listed.contains(HomeLibrary(id: $0.key, kind: .series)) }
        cache.movies.merge(current.movies) { _, new in new }
        cache.series.merge(current.series) { _, new in new }
        return cache
    }

    func place(_ target: HomeTarget) -> HomeAvailability? {
        let id = target.media.value
        var result: BrowseDetailRoute?
        if target.kind == .movie {
            for (owner, cache) in movies {
                guard let movie = cache.movieById(id) else { continue }
                guard result == nil, cache.hasUniqueMovie(id),
                      movie.libraryId.canonical == owner, let library = BrowseID(owner) else { return .unavailable }
                result = BrowseDetailRoute(kind: .movie, media: target.media, library: library)
            }
        } else {
            for (owner, cache) in series {
                let parent: String
                switch target.kind {
                case .movie: continue
                case .series:
                    guard cache.seriesById(id) != nil else { continue }
                    parent = id
                case .season:
                    guard let season = cache.seasonById(id) else { continue }
                    guard cache.hasUniqueSeason(id), season.libraryId.canonical == owner else { return .unavailable }
                    parent = season.seriesId.canonical
                case .episode:
                    guard let episode = cache.episodeById(id) else { continue }
                    guard cache.hasUniqueEpisode(id), episode.libraryId.canonical == owner else { return .unavailable }
                    parent = episode.seriesId.canonical
                    let seasonID = episode.seasonId.canonical
                    if let season = cache.seasonById(seasonID) {
                        guard cache.hasUniqueSeason(seasonID), season.libraryId.canonical == owner,
                              season.seriesId.canonical == parent else { return .unavailable }
                    }
                }
                guard result == nil, cache.hasUniqueSeries(parent), let show = cache.seriesById(parent),
                      show.libraryId.canonical == owner, let library = BrowseID(owner), let series = BrowseID(parent)
                else { return .unavailable }
                result = BrowseDetailRoute(kind: target.kind, media: target.media,
                                           series: target.kind == .series ? nil : series, library: library)
            }
        }
        return result.map(HomeAvailability.placed)
    }

    private mutating func ref(_ kind: HomeMediaKind, _ media: String) -> BrowseMediaRef? {
        guard let id = BrowseID(media) else { return nil }
        let ref = BrowseMediaRef(kind: kind.browse, media: id, library: nil)
        let target = HomeTarget(ref)
        switch place(target) {
        case .placed(let route):
            return BrowseMediaRef(kind: kind.browse, media: id, series: route.series, library: route.library)
        case .unavailable:
            unavailable.insert(target)
        default: break
        }
        return ref
    }

    /// The row as Browse shows it; nil when an identity is not a UUID (which
    /// client-core's checks already rule out).
    mutating func row(_ row: HomeRow) -> HomeFeedRow? {
        var items: [HomeFeedItem] = []
        for item in row.items {
            guard let media = ref(item.mediaKind, item.mediaId) else { return nil }
            var playback: HomePlayback?
            if let action = item.playback {
                guard let target = ref(action.targetMediaKind, action.targetMediaId) else { return nil }
                playback = HomePlayback(target: target, hint: action.hint.browse)
            }
            items.append(HomeFeedItem(
                id: item.id, media: media, title: item.title, subtitle: item.subtitle,
                poster: item.posterIid.map { BrowseImageKey(iid: $0, category: .poster) },
                backdrop: item.backdropIid.map { BrowseImageKey(iid: $0, category: .backdrop) },
                watch: item.watch.map { watch in
                    HomeWatch(state: watch.status.browse, progress: watch.progress.map(Double.init),
                              positionSeconds: watch.positionSeconds.map(Double.init),
                              durationSeconds: watch.durationSeconds.map(Double.init))
                },
                playback: playback))
        }
        return HomeFeedRow(key: row.rowKey, kind: row.rowType.browse, title: row.title, position: Int(row.position),
                           pinned: row.pinned, hidden: row.hidden, state: row.status.browse, items: items,
                           reason: row.reason, unavailableReason: row.unavailableReason,
                           collection: row.collectionId.flatMap { BrowseID($0) })
    }
}

private extension HomeTarget {
    var contentID: ContentId {
        let type: HomeMediaKind = switch kind {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
        return type.contentId(media.value)
    }
}

extension HomeMediaKind {
    var browse: BrowseMediaKind {
        switch self {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
    }
}

extension HomeRowType {
    var browse: HomeRowKind {
        switch self {
        case .continueWatching: .continueWatching
        case .collection: .collection
        case .channels: .channels
        }
    }
}

extension HomeRowStatus {
    var browse: HomeRowState {
        switch self {
        case .ready: .ready
        case .empty: .empty
        case .hidden: .hidden
        case .unavailable: .unavailable
        }
    }
}

extension HomeWatchStatus {
    var browse: HomeWatchState {
        switch self {
        case .unwatched: .unwatched
        case .inProgress: .inProgress
        case .completed: .completed
        }
    }
}

extension HomePlayHint {
    var browse: HomePlaybackHint {
        switch self {
        case .play: .play
        case .resume: .resume
        case .nextEpisode: .nextEpisode
        }
    }
}
