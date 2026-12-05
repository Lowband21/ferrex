import Foundation
import UIKit
import Observation
import FerrexPresentationCore

// The development composition's data sources. They implement the same
// protocols the client data layer (slice 8, after U4) will implement over
// `SessionModel.send`, answering from `DevelopmentLibrary` in memory: no
// network, Keychain or file is touched, and every answer is immediate.

/// What has been watched in the development library, shared by Home's
/// Continue Watching, the detail pages and the cards' badges.
@MainActor
@Observable
final class DevelopmentWatchState {
    struct Progress: Hashable, Sendable {
        var position: Double
        var duration: Double
        var completed: Bool
    }

    private(set) var progress: [String: Progress] = [:]
    /// Bumps on every write, for pages that read again (`DetailChangeSignal`).
    private(set) var revision: UInt64 = 0

    init() {
        let show = DevelopmentLibrary.series[0]
        progress[DevelopmentLibrary.movies[1].id] = Progress(position: 2_328, duration: 5_820, completed: false)
        progress[show.episodes[0].id] = Progress(position: 2_700, duration: 2_700, completed: true)
        progress[show.episodes[1].id] = Progress(position: 810, duration: 2_700, completed: false)
    }

    func set(_ id: String, _ value: Progress?) {
        progress[id] = value
        revision &+= 1
    }
}

extension DevelopmentWatchState: DetailChangeSignal {}

/// Libraries and their server-ordered cards (title order; the editor offers
/// only the title sort, so nothing pretends to filter).
@MainActor
final class DevelopmentCatalog: LibraryCatalog {
    private let watch: DevelopmentWatchState

    init(watch: DevelopmentWatchState) {
        self.watch = watch
    }

    static let movies = BrowseLibrary(id: BrowseID(DevelopmentLibrary.moviesLibrary)!, name: "Movies", kind: .movies)
    static let shows = BrowseLibrary(id: BrowseID(DevelopmentLibrary.showsLibrary)!, name: "Shows", kind: .series)

    static let capabilities = LibraryIndexCapabilities(
        schemaVersion: 1, allLibrariesV1: true, libraryScopedIndicesV1: true,
        supportedSorts: [BrowseSortField.title.rawValue], supportedFilterModes: [], maxMembers: 1_000)

    func libraries() async -> LibraryCatalogSnapshot {
        LibraryCatalogSnapshot(libraries: [Self.movies, Self.shows],
                               status: LibraryCacheStatus(freshness: .fresh, health: "Development library."))
    }

    func query(_ query: LibraryBrowseQuery, in library: BrowseLibrary) async -> LibraryQueryResponse {
        var cards = library.kind == .movies ? DevelopmentLibrary.movies.map(card) : DevelopmentLibrary.series.map(card)
        cards.sort { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
        if query.direction == .descending { cards.reverse() }
        return LibraryQueryResponse(capabilities: Self.capabilities, outcome: .success(LibraryQueryPage(
            query: query, counts: LibraryIndexCounts(total: cards.count, matched: cards.count), cards: cards)))
    }

    func retrySync(_ library: BrowseLibrary?) async {}

    private func card(_ movie: DevelopmentLibrary.Movie) -> BrowseCard {
        let id = BrowseID(movie.id)!
        let done = watch.progress[movie.id]
        return BrowseCard(key: "movie:\(Self.movies.id.value):\(movie.id)", title: movie.title, subtitle: movie.year,
                          route: BrowseDetailRoute(kind: .movie, media: id, library: Self.movies.id),
                          facts: BrowseCardFacts(year: movie.year, runtimeMinutes: movie.minutes, genres: movie.genres,
                                                 synopsis: movie.overview),
                          watch: BrowseWatchCounts(watched: done?.completed == true ? 1 : 0, total: 1,
                                                   inProgress: done.map { $0.completed ? 0 : 1 } ?? 0))
    }

    private func card(_ show: DevelopmentLibrary.Series) -> BrowseCard {
        let id = BrowseID(show.id)!
        let watched = show.episodes.filter { watch.progress[$0.id]?.completed == true }.count
        let started = show.episodes.filter { watch.progress[$0.id].map { !$0.completed } ?? false }.count
        return BrowseCard(key: "series:\(Self.shows.id.value):\(show.id)", title: show.title, subtitle: show.year,
                          route: BrowseDetailRoute(kind: .series, media: id, library: Self.shows.id),
                          facts: BrowseCardFacts(year: show.year, genres: show.genres, synopsis: show.overview),
                          watch: BrowseWatchCounts(watched: UInt32(watched), total: UInt32(show.episodes.count),
                                                   inProgress: UInt32(started)))
    }
}

/// Home: Continue Watching from the watch state, then two shelves.
@MainActor
final class DevelopmentHome: HomeFeed {
    private let watch: DevelopmentWatchState

    init(watch: DevelopmentWatchState) {
        self.watch = watch
    }

    func home() async -> HomeFeedOutcome {
        var continuing: [HomeFeedItem] = []
        for movie in DevelopmentLibrary.movies {
            guard let progress = watch.progress[movie.id], !progress.completed else { continue }
            let ref = BrowseMediaRef(kind: .movie, media: BrowseID(movie.id)!, library: DevelopmentCatalog.movies.id)
            continuing.append(HomeFeedItem(
                id: "continue-\(movie.id)", media: ref, title: movie.title, subtitle: movie.year,
                watch: HomeWatch(state: .inProgress, progress: progress.position / progress.duration,
                                 positionSeconds: progress.position, durationSeconds: progress.duration),
                playback: HomePlayback(target: ref, hint: .resume)))
        }
        for show in DevelopmentLibrary.series {
            guard let episode = show.episodes.first(where: { watch.progress[$0.id].map { !$0.completed } ?? false }),
                  let progress = watch.progress[episode.id] else { continue }
            let series = BrowseID(show.id)!
            continuing.append(HomeFeedItem(
                id: "continue-\(episode.id)",
                media: BrowseMediaRef(kind: .series, media: series, library: DevelopmentCatalog.shows.id),
                title: show.title, subtitle: "S\(episode.season) · E\(episode.number)",
                watch: HomeWatch(state: .inProgress, progress: progress.position / progress.duration,
                                 positionSeconds: progress.position, durationSeconds: progress.duration),
                playback: HomePlayback(target: BrowseMediaRef(kind: .episode, media: BrowseID(episode.id)!, series: series,
                                                              library: DevelopmentCatalog.shows.id), hint: .resume)))
        }
        let movies = DevelopmentLibrary.movies.map { movie in
            HomeFeedItem(id: "movie-\(movie.id)",
                         media: BrowseMediaRef(kind: .movie, media: BrowseID(movie.id)!, library: DevelopmentCatalog.movies.id),
                         title: movie.title, subtitle: movie.year)
        }
        let shows = DevelopmentLibrary.series.map { show in
            HomeFeedItem(id: "series-\(show.id)",
                         media: BrowseMediaRef(kind: .series, media: BrowseID(show.id)!, library: DevelopmentCatalog.shows.id),
                         title: show.title, subtitle: show.year)
        }
        return .ready(HomeSnapshot(rows: [
            HomeFeedRow(key: "continue_watching", kind: .continueWatching, title: "Continue Watching", position: 0,
                        state: continuing.isEmpty ? .empty : .ready, items: continuing),
            HomeFeedRow(key: "development_movies", kind: .collection, title: "Movies", position: 1, state: .ready,
                        items: movies, reason: "Development library"),
            HomeFeedRow(key: "development_shows", kind: .collection, title: "Shows", position: 2, state: .ready,
                        items: shows, reason: "Development library"),
        ]))
    }
}

/// Title search over the development library; no Discover.
@MainActor
final class DevelopmentSearch: SearchService {
    let supportsDiscovery = false

    func search(_ request: MediaSearchRequest) async -> MediaSearchOutcome {
        let needle = request.text
        let rows: [MediaSearchRow]
        switch request.tab {
        case .movies:
            rows = DevelopmentLibrary.movies.filter { $0.title.localizedCaseInsensitiveContains(needle) }.map { movie in
                let id = BrowseID(movie.id)!
                return .resolved(MediaSearchResult(
                    kind: .movie, media: id, title: movie.title, subtitle: movie.year,
                    route: BrowseDetailRoute(kind: .movie, media: id, library: DevelopmentCatalog.movies.id),
                    group: movie.id))
            }
        case .series:
            rows = DevelopmentLibrary.series.filter { $0.title.localizedCaseInsensitiveContains(needle) }.map { show in
                let id = BrowseID(show.id)!
                return .resolved(MediaSearchResult(
                    kind: .series, media: id, title: show.title, subtitle: show.year,
                    route: BrowseDetailRoute(kind: .series, media: id, library: DevelopmentCatalog.shows.id),
                    group: show.id))
            }
        }
        return rows.isEmpty ? .noResults(query: needle)
            : .results(MediaSearchPage(query: needle, rows: rows, totalGroups: rows.count))
    }

    func discover(_ text: String) async -> MediaSearchOutcome { .noResults(query: text) }
}

/// No artwork: the development library has none, so every slot shows its placeholder.
@MainActor
final class DevelopmentImages: BrowseImageSource, DetailImageSource {
    func image(for key: BrowseImageKey) async -> UIImage? { nil }
    func image(for ref: DetailImageRef, size: CGSize, scale: CGFloat) async -> UIImage? { nil }
}

/// Detail records built from the development library.
@MainActor
final class DevelopmentDetailRecords: DetailRecordSource {
    func record(for item: ItemKey) async -> DetailRecordLoad {
        let id = item.media.lowercased()
        if let movie = DevelopmentLibrary.findMovie(id) { return .loaded(.movie(Self.movie(movie)), freshness: .fresh) }
        if let show = DevelopmentLibrary.findSeries(id) {
            return .loaded(.series(Self.series(show), seasons: show.seasons.map { Self.season($0, show) },
                                   episodes: .available(show.episodes.map { Self.episode($0, show) })), freshness: .fresh)
        }
        if case let (show, season)? = DevelopmentLibrary.findSeason(id) {
            return .loaded(.season(Self.season(season, show), series: Self.series(show),
                                   episodes: show.episodes.filter { $0.season == season.number }.map { Self.episode($0, show) }),
                           freshness: .fresh)
        }
        if case let (show, episode)? = DevelopmentLibrary.findEpisode(id) {
            return .loaded(.episode(Self.episode(episode, show), series: Self.series(show),
                                    siblings: show.episodes.filter { $0.season == episode.season }.map { Self.episode($0, show) }),
                           freshness: .fresh)
        }
        return .loaded(.missing(title: "Not in the development library",
                                message: "This title is not part of the development composition's library."),
                       freshness: .fresh)
    }

    static func movie(_ movie: DevelopmentLibrary.Movie) -> DetailMovie {
        DetailMovie(id: movie.id, library: DevelopmentLibrary.moviesLibrary, title: movie.title, overview: movie.overview,
                    releaseDate: "\(movie.year)-01-01", runtimeMinutes: movie.minutes, genres: movie.genres, playable: true)
    }

    static func series(_ show: DevelopmentLibrary.Series) -> DetailSeries {
        DetailSeries(id: show.id, library: DevelopmentLibrary.showsLibrary, title: show.title, overview: show.overview,
                     firstAirDate: "\(show.year)-01-01", seasonCount: show.seasons.count, episodeCount: show.episodes.count,
                     genres: show.genres)
    }

    static func season(_ season: DevelopmentLibrary.Season, _ show: DevelopmentLibrary.Series) -> DetailSeason {
        DetailSeason(id: season.id, number: season.number, title: "Season \(season.number)",
                     episodeCount: show.episodes.filter { $0.season == season.number }.count)
    }

    static func episode(_ episode: DevelopmentLibrary.Episode, _ show: DevelopmentLibrary.Series) -> DetailEpisode {
        DetailEpisode(id: episode.id, library: DevelopmentLibrary.showsLibrary, series: show.id,
                      season: show.seasons.first { $0.number == episode.season }?.id, seasonNumber: episode.season,
                      episodeNumber: episode.number, title: episode.title, overview: episode.overview, runtimeMinutes: 45,
                      playable: true)
    }
}

/// Watch state for detail pages, read from and written to `DevelopmentWatchState`.
@MainActor
final class DevelopmentDetailWatch: DetailWatchSource {
    private let state: DevelopmentWatchState

    init(state: DevelopmentWatchState) {
        self.state = state
    }

    func snapshot(for record: DetailRecord) async -> DetailWatchSnapshot {
        var snapshot = DetailWatchSnapshot(availability: .ready)
        for (id, value) in state.progress {
            snapshot.progress[id] = DetailProgress(positionSeconds: value.position, durationSeconds: value.duration,
                                                   completed: value.completed)
        }
        let show: DevelopmentLibrary.Series? = switch record {
        case .series(let series, _, _): DevelopmentLibrary.findSeries(series.id)
        case .season(_, let series?, _), .episode(_, let series?, _): DevelopmentLibrary.findSeries(series.id)
        default: nil
        }
        if let show {
            var episodes: [MediaKey: EpisodeWatch] = [:]
            var seasons: [UInt32: DetailWatchCounts] = [:]
            for episode in show.episodes {
                let progress = state.progress[episode.id]
                let watch: EpisodeWatch = progress.map { $0.completed ? .completed : .inProgress } ?? .unwatched
                episodes[episode.id] = watch
                var counts = seasons[episode.season] ?? DetailWatchCounts(watched: 0, total: 0)
                counts.total += 1
                if watch == .completed { counts.watched += 1 }
                if watch == .inProgress { counts.inProgress += 1 }
                seasons[episode.season] = counts
            }
            let watched = UInt32(episodes.values.filter { $0 == .completed }.count)
            let started = UInt32(episodes.values.filter { $0 == .inProgress }.count)
            snapshot.series = DetailSeriesWatch(
                counts: DetailWatchCounts(watched: watched, total: UInt32(show.episodes.count), inProgress: started,
                                          completed: watched == UInt32(show.episodes.count)),
                seasons: seasons, episodes: episodes)
        }
        return snapshot
    }

    func perform(_ command: WatchCommand, on target: DetailWatchTarget, for record: DetailRecord) async -> DetailWatchSnapshot {
        if case .media(let key, _) = target {
            let id = key.lowercased()
            let duration = state.progress[id]?.duration ?? 3_600
            switch command {
            case .markWatched: state.set(id, DevelopmentWatchState.Progress(position: duration, duration: duration, completed: true))
            case .markUnwatched, .clearProgress: state.set(id, nil)
            case .undo, .reload, .retryWrite: break
            }
        }
        return await snapshot(for: record)
    }
}

/// Restore reads over the development library: an item it does not hold is
/// missing; the stored envelope is admitted as it was.
struct DevelopmentRestoreReader: ShellRestoreReader {
    let known: Set<String>

    init(known: Set<String> = DevelopmentLibrary.mediaIDs) {
        self.known = known
    }

    func read(_ request: ShellRestoreRequest) async -> ShellRestoreRead? {
        ShellRestoreRead(missingItems: request.items.filter { !known.contains($0.media.lowercased()) },
                         envelope: request.envelope)
    }
}
