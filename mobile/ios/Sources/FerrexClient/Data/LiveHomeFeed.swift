import Foundation
import FerrexFoundation
import FerrexConnectFfi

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
/// - Home items carry no library. Each is placed with the library sync cache
///   only (Android's `DetailCache.libraryId`): a movie in a cached movie
///   library, a series, season or episode in a cached series archive, and only
///   in a library the grant permits. Home never starts a sync; an item the
///   cache cannot place has no detail route and says so.
/// - A refusal or a mismatch is a failure Home shows with Retry; nothing is
///   retried on its own.
/// - The read is the session's, not the view's: leaving Home cancels the
///   view's task, and a read cancelled with it would end as an error that
///   nothing reads again. A session change still ends it (the seam answers
///   stale, and every await re-checks the scope).
@MainActor
final class LiveHomeFeed: HomeFeed {
    static let capabilitiesPath = "api/v1/native-capabilities"

    private weak var data: LiveClientData?

    init(data: LiveClientData) {
        self.data = data
    }

    func home() async -> HomeFeedOutcome {
        guard let data, let scope = data.scope else { return .failure("Sign in to load Home.") }
        let work = Task { @MainActor () throws -> HomeFeedOutcome in try await self.read(data, scope) }
        do {
            return try await work.value
        } catch {
            return .failure("The Home read stopped. Retry.")
        }
    }

    private func read(_ data: LiveClientData, _ scope: LibraryScope) async throws -> HomeFeedOutcome {
        let stale = HomeFeedOutcome.failure(ClientCoreReadFailure.transport(.stale).message)
        let ask = NativeRequest(.get, path: Self.capabilitiesPath, accept: .json, evidence: [.reachability])
        let capabilities: HomeCapabilities
        switch try await ClientCoreReads.exchange(data.send, ask).flatMap({ answer in
            ClientCoreReads.decoding {
                try decodeHomeCapabilities(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
        }) {
        case .failure(let failure): return .failure(failure.message)
        case .success(let decoded): capabilities = decoded
        }
        guard data.scope == scope else { return stale }
        guard ClientCoreReads.canonical(capabilities.serverId) == scope.grant.serverID,
              let homeRead = capabilities.read else {
            return .unsupported
        }
        guard let request = ClientCoreReads.get(homeRead.path, evidence: [.reachability, .accessRefusal]) else {
            return .failure(ClientCoreReadFailure.response(.Malformed).message)
        }
        let answer: ClientCoreAnswer
        switch try await ClientCoreReads.exchange(data.send, request) {
        case .failure(let failure): return .failure(failure.message)
        case .success(let received): answer = received
        }
        guard data.scope == scope else { return stale }
        let grant = scope.grant
        let decoded = await Task.detached(priority: .userInitiated) {
            HomeDecoding.rows(read: homeRead, answer: answer, grant: grant)
        }.value
        guard data.scope == scope else { return stale }
        let rows: [HomeRow]
        switch decoded {
        case .failure(let failure): return .failure(failure.message)
        case .success(let decodedRows): rows = decodedRows
        }
        let placement = await HomePlacement.load(data, scope)
        guard data.scope == scope else { return stale }
        var shown: [HomeFeedRow] = []
        for row in rows {
            guard let mapped = placement.row(row) else { return .failure(ClientCoreReadFailure.response(.Malformed).message) }
            shown.append(mapped)
        }
        return .ready(HomeSnapshot(rows: shown))
    }
}

/// Home's decode, off the main actor: the handle stays here and only its
/// windows' rows leave.
enum HomeDecoding {
    static func rows(read: HomeRead, answer: ClientCoreAnswer, grant: ContentGrant)
        -> Result<[HomeRow], ClientCoreReadFailure> {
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
        return .success(rows)
    }
}

/// Where Home's items live, read from the library sync cache: the permitted
/// libraries' cached movie batches and series archives at the time of the read.
@MainActor
struct HomePlacement {
    let movies: [MovieLibraryAccessor]
    let series: [SeriesLibraryAccessor]
    let permitted: Set<String>

    /// The bound scope's cached libraries. It waits only for the library list,
    /// never for a sync, and starts none.
    static func load(_ data: LiveClientData, _ scope: LibraryScope) async -> HomePlacement {
        await data.librariesListed()
        let repository = data.repository
        guard data.scope == scope, repository.state.scope == scope else {
            return HomePlacement(movies: [], series: [], permitted: scope.permitted)
        }
        var movies: [MovieLibraryAccessor] = []
        var series: [SeriesLibraryAccessor] = []
        for library in repository.state.libraries where scope.permits(library.id) {
            switch library.kind {
            case .movies: if let cached = await repository.movies(scope, library: library.id) { movies.append(cached) }
            case .series: if let cached = await repository.series(scope, library: library.id) { series.append(cached) }
            case .unknown: break
            }
        }
        return HomePlacement(movies: movies, series: series, permitted: scope.permitted)
    }

    /// The library holding `media`, and a season's or episode's series; nil when
    /// no cached library holds it, or the one that does is not permitted.
    func place(_ kind: HomeMediaKind, _ media: String) -> (library: BrowseID, series: BrowseID?)? {
        func permitted(_ library: String, series: String?) -> (library: BrowseID, series: BrowseID?)? {
            guard self.permitted.contains(library), let id = BrowseID(library) else { return nil }
            return (id, series.flatMap { BrowseID($0) })
        }
        switch kind {
        case .movie:
            for cached in movies {
                if let movie = cached.movieById(media) { return permitted(movie.libraryId.canonical, series: nil) }
            }
        case .series:
            for cached in series {
                if let found = cached.seriesById(media) { return permitted(found.libraryId.canonical, series: nil) }
            }
        case .episode:
            for cached in series {
                if let episode = cached.episodeById(media) {
                    return permitted(episode.libraryId.canonical, series: episode.seriesId.canonical)
                }
            }
        case .season:
            for cached in series {
                if let season = cached.seasonById(media) {
                    let parent = season.seriesId.canonical
                    guard let owner = cached.seriesById(parent) else { return nil }
                    return permitted(owner.libraryId.canonical, series: parent)
                }
            }
        }
        return nil
    }

    func ref(_ kind: HomeMediaKind, _ media: String) -> BrowseMediaRef? {
        guard let id = BrowseID(media) else { return nil }
        let placed = place(kind, media)
        return BrowseMediaRef(kind: kind.browse, media: id, series: placed?.series, library: placed?.library)
    }

    /// The row as Browse shows it; nil when an identity is not a UUID (which
    /// client-core's checks already rule out).
    func row(_ row: HomeRow) -> HomeFeedRow? {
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
