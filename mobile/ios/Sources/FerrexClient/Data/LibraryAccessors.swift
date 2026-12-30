import Foundation
import FlatBuffers
import FerrexFoundation

// Immutable views over one library's verified, cached payloads (Android
// `MovieLibraryAccessor` and `SeriesLibraryAccessor`). Each is built once from
// a cache snapshot and only reads FlatBuffers that nothing ever mutates, so it
// may be handed across isolation (`@unchecked Sendable`).

/// One movie library's cached batches, in batch order.
final class MovieLibraryAccessor: @unchecked Sendable {
    let batchIds: [UInt32]
    /// Every item in every batch, as Android counts it.
    let itemCount: Int
    private let movies: [ferrex_media_MovieReference]
    private let identities: ReferenceIdentityIndex

    init(_ batches: [ParsedMovieBatch]) {
        let ordered = batches.enumerated().sorted { ($0.element.batchId, $0.offset) < ($1.element.batchId, $1.offset) }
            .map { $0.element }
        batchIds = ordered.map(\.batchId)
        itemCount = ordered.reduce(0) { $0 + $1.itemCount }
        var movies: [ferrex_media_MovieReference] = []
        for batch in ordered {
            for item in batch.data.items where item.variantType == .moviereference {
                if let movie = item.variant(type: ferrex_media_MovieReference.self) { movies.append(movie) }
            }
        }
        self.movies = movies
        identities = ReferenceIdentityIndex(movies.map { $0.id.canonical })
    }

    var movieCount: Int { movies.count }

    /// Distinct movie identities (Android `distinctMovieIdentityCount`); less
    /// than `movieCount` when batches repeat a movie.
    var distinctMovieCount: Int { identities.count }

    func hasUniqueMovie(_ id: String) -> Bool { identities.isUnique(id) }

    /// The last movie with this identity (Android `movieById`).
    func movieById(_ id: String) -> ferrex_media_MovieReference? {
        identities.last(id).map { movies[$0] }
    }
}

/// Aggregated once per immutable snapshot. Keep each maximum independent.
/// A missing file size makes a total unreliable even when video data exists.
struct SeriesVideo {
    private(set) var resolution: UInt32?
    private(set) var bitrate: UInt64?
    private var bytes: UInt64? = 0
    var fileSize: UInt64? { bytes.flatMap { $0 > 0 ? $0 : nil } }

    mutating func include(_ file: ferrex_files_MediaFile?) {
        if let metadata = file?.metadata {
            if metadata.height > (resolution ?? 0) { resolution = metadata.height }
            if metadata.bitrate > (bitrate ?? 0) { bitrate = metadata.bitrate }
        }
        guard let size = file?.size, size > 0, let total = bytes, size <= UInt64(Int64.max) - total else {
            bytes = nil
            return
        }
        bytes = total + size
    }
}

/// One series library's cached bundles, in series order.
final class SeriesLibraryAccessor: @unchecked Sendable {
    let seriesIds: [String]
    let itemCount: Int
    private let bundles: [ParsedSeriesBundle]
    private let series: [ferrex_media_SeriesReference]
    private let seasons: [ferrex_media_SeasonReference]
    private let episodes: [ferrex_media_EpisodeReference]
    private let seriesIdentities: ReferenceIdentityIndex
    private let seasonIdentities: ReferenceIdentityIndex
    private let episodeIdentities: ReferenceIdentityIndex
    private struct VideoOwner: Hashable {
        let series: String
        let library: String
    }
    private let videos: [VideoOwner: SeriesVideo]
    /// The flattened indexes alone cannot tell whether a child was
    /// delivered in the bundle of the series it names.
    private enum Member: Hashable {
        case series(String), season(String), episode(String)
    }
    private let misplaced: Set<Member>

    init(_ bundles: [ParsedSeriesBundle]) {
        let ordered = bundles.enumerated().sorted { ($0.element.seriesId, $0.offset) < ($1.element.seriesId, $1.offset) }
            .map { $0.element }
        self.bundles = ordered
        seriesIds = ordered.map(\.seriesId)
        itemCount = ordered.reduce(0) { $0 + $1.itemCount }
        var series: [ferrex_media_SeriesReference] = []
        var seasons: [(ferrex_media_SeasonReference, String, Int)] = []
        var episodes: [(ferrex_media_EpisodeReference, String, Int, Int)] = []
        var misplaced = Set<Member>()
        var videos: [VideoOwner: SeriesVideo] = [:]
        for bundle in ordered {
            for item in bundle.data.items {
                switch item.variantType {
                case .seriesreference:
                    if let value = item.variant(type: ferrex_media_SeriesReference.self) {
                        let id = value.id.canonical
                        if id != bundle.seriesId { misplaced.insert(.series(id)) }
                        series.append(value)
                    }
                case .seasonreference:
                    if let value = item.variant(type: ferrex_media_SeasonReference.self) {
                        let parent = value.seriesId.canonical
                        if parent != bundle.seriesId { misplaced.insert(.season(value.id.canonical)) }
                        seasons.append((value, parent, Int(value.seasonNumber)))
                    }
                case .episodereference:
                    if let value = item.variant(type: ferrex_media_EpisodeReference.self) {
                        let parent = value.seriesId.canonical
                        if parent != bundle.seriesId {
                            misplaced.insert(.episode(value.id.canonical))
                        } else {
                            let library = value.libraryId.canonical
                            let key = VideoOwner(series: parent, library: library)
                            let file = value.file
                            let owner = file?.libraryId?.canonical ?? library
                            videos[key, default: SeriesVideo()].include(owner == library ? file : nil)
                        }
                        episodes.append((value, parent, Int(value.seasonNumber), Int(value.episodeNumber)))
                    }
                default:
                    break
                }
            }
        }
        // Seasons and episodes in (series, season, episode) order; ties keep bundle order.
        let orderedSeasons = seasons.enumerated().sorted {
            ($0.element.1, $0.element.2, $0.offset) < ($1.element.1, $1.element.2, $1.offset)
        }.map { $0.element.0 }
        let orderedEpisodes = episodes.enumerated().sorted {
            ($0.element.1, $0.element.2, $0.element.3, $0.offset) < ($1.element.1, $1.element.2, $1.element.3, $1.offset)
        }.map { $0.element.0 }
        self.series = series
        self.seasons = orderedSeasons
        self.episodes = orderedEpisodes
        self.misplaced = misplaced
        self.videos = videos
        seriesIdentities = ReferenceIdentityIndex(series.map { $0.id.canonical })
        seasonIdentities = ReferenceIdentityIndex(orderedSeasons.map { $0.id.canonical })
        episodeIdentities = ReferenceIdentityIndex(orderedEpisodes.map { $0.id.canonical })
    }

    var seriesCount: Int { series.count }

    func video(for series: ferrex_media_SeriesReference) -> SeriesVideo? {
        let id = series.id.canonical
        guard hasUniqueSeries(id) else { return nil }
        return videos[VideoOwner(series: id, library: series.libraryId.canonical)]
    }

    func hasUniqueSeries(_ id: String) -> Bool { seriesIdentities.isUnique(id) && !misplaced.contains(.series(id)) }
    func hasUniqueSeason(_ id: String) -> Bool { seasonIdentities.isUnique(id) && !misplaced.contains(.season(id)) }
    func hasUniqueEpisode(_ id: String) -> Bool { episodeIdentities.isUnique(id) && !misplaced.contains(.episode(id)) }

    /// The last series with this identity (Android `seriesById`).
    func seriesById(_ id: String) -> ferrex_media_SeriesReference? {
        seriesIdentities.last(id).map { series[$0] }
    }

    /// The first season with this identity in (series, season) order.
    func seasonById(_ id: String) -> ferrex_media_SeasonReference? {
        seasonIdentities.first(id).map { seasons[$0] }
    }

    /// The first episode with this identity in (series, season, episode) order.
    func episodeById(_ id: String) -> ferrex_media_EpisodeReference? {
        episodeIdentities.first(id).map { episodes[$0] }
    }

    /// The seasons and episodes of one series' own bundle, in bundle item order
    /// (Android `bundleForSeries`); nil when no bundle holds the series.
    func bundle(for seriesId: String) -> SeriesBundleView? {
        guard let bundle = bundles.first(where: { $0.seriesId == seriesId }) else { return nil }
        var series: [ferrex_media_SeriesReference] = []
        var seasons: [ferrex_media_SeasonReference] = []
        var episodes: [ferrex_media_EpisodeReference] = []
        for item in bundle.data.items {
            switch item.variantType {
            case .seriesreference:
                if let value = item.variant(type: ferrex_media_SeriesReference.self), value.id.canonical == seriesId {
                    series.append(value)
                }
            case .seasonreference:
                if let value = item.variant(type: ferrex_media_SeasonReference.self), value.seriesId.canonical == seriesId {
                    seasons.append(value)
                }
            case .episodereference:
                if let value = item.variant(type: ferrex_media_EpisodeReference.self), value.seriesId.canonical == seriesId {
                    episodes.append(value)
                }
            default:
                break
            }
        }
        return SeriesBundleView(seriesId: seriesId, series: series, seasons: seasons, episodes: episodes)
    }
}

/// One series' references from its own bundle.
struct SeriesBundleView {
    let seriesId: String
    let series: [ferrex_media_SeriesReference]
    let seasons: [ferrex_media_SeasonReference]
    let episodes: [ferrex_media_EpisodeReference]

    func episodes(inSeason number: Int) -> [ferrex_media_EpisodeReference] {
        episodes.filter { Int($0.seasonNumber) == number }
    }
}

/// First and last position of each identity, built once per snapshot.
private struct ReferenceIdentityIndex {
    private var firstPosition: [String: Int] = [:]
    private var lastPosition: [String: Int] = [:]

    init(_ identities: [String]) {
        for (position, identity) in identities.enumerated() {
            if firstPosition[identity] == nil { firstPosition[identity] = position }
            lastPosition[identity] = position
        }
    }

    /// Distinct identities.
    var count: Int { lastPosition.count }

    func isUnique(_ canonicalID: String) -> Bool {
        guard let first = firstPosition[canonicalID] else { return false }
        return first == lastPosition[canonicalID]
    }

    func first(_ identity: String) -> Int? {
        LibraryIdentity.canonical(identity).flatMap { firstPosition[$0] }
    }

    func last(_ identity: String) -> Int? {
        LibraryIdentity.canonical(identity).flatMap { lastPosition[$0] }
    }
}
