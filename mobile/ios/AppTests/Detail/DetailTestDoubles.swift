import Foundation
import Observation
import FerrexPresentationCore
@testable import FerrexClient

// Fakes for the detail slice's seams, and offline fixture records. Nothing
// here touches the network, the Keychain or a live session.

@MainActor
final class FakeDetailRecords: DetailRecordSource {
    /// Loads to return in order; the last one repeats.
    var loads: [DetailRecordLoad]
    private(set) var requested: [ItemKey] = []
    /// What the server says about the source, in order; the last one repeats.
    var sources: [PlaysFrom?] = [nil]
    private(set) var asked: [ItemKey] = []

    init(_ loads: [DetailRecordLoad]) {
        self.loads = loads
    }

    func record(for item: ItemKey) async -> DetailRecordLoad {
        requested.append(item)
        return loads.count > 1 ? loads.removeFirst() : loads[0]
    }

    func playsFrom(_ item: ItemKey) async -> PlaysFrom? {
        asked.append(item)
        return sources.count > 1 ? sources.removeFirst() : sources[0]
    }
}

struct PerformedWatch: Equatable {
    let command: WatchCommand
    let target: DetailWatchTarget
}

@MainActor
final class FakeDetailWatch: DetailWatchSource {
    var current: DetailWatchSnapshot
    /// The state a write settles to.
    var afterWrite: DetailWatchSnapshot?
    /// Read while a write runs, to observe what the page shows meanwhile.
    var probe: (() -> String?)?
    private(set) var probed: [String?] = []
    private(set) var performed: [PerformedWatch] = []
    private(set) var reads = 0

    init(_ current: DetailWatchSnapshot) {
        self.current = current
    }

    func snapshot(for record: DetailRecord) async -> DetailWatchSnapshot {
        reads += 1
        return current
    }

    func perform(_ command: WatchCommand, on target: DetailWatchTarget, for record: DetailRecord) async -> DetailWatchSnapshot {
        performed.append(PerformedWatch(command: command, target: target))
        if let probe {
            probed.append(probe())
        }
        if let afterWrite {
            current = afterWrite
        }
        return current
    }
}

@MainActor
final class FakeDetailPlayback: DetailPlaybackRequesting {
    var catchUpBlocker: String?
    var supportsStory = true
    func storyAvailable(for file: String) async -> Bool { supportsStory }
    private(set) var requests: [DetailPlayRequest] = []

    func play(_ request: DetailPlayRequest) {
        requests.append(request)
    }
}

@MainActor
final class FakeDetailNavigator: DetailNavigating {
    enum Call: Equatable {
        case open(Surface, CallerToken)
        case series(ItemKey, SeriesSelection, SeriesNavigation, CallerToken)
        case back
    }

    var caller = CallerToken(frame: 7, visit: 3, epoch: 1)
    var seriesSelection: SeriesSelection?
    private(set) var calls: [Call] = []

    func open(_ surface: Surface, caller: CallerToken) {
        calls.append(.open(surface, caller))
    }

    func navigateSeries(_ series: ItemKey, selection: SeriesSelection, action: SeriesNavigation, caller: CallerToken) {
        calls.append(.series(series, selection, action, caller))
    }

    func back() {
        calls.append(.back)
    }
}

@MainActor
@Observable
final class FakeDetailReadiness: DetailReadinessProviding {
    var readiness = DetailFixtures.online
}

@MainActor
final class FakeDetailRecovery: DetailRecoveryHandling {
    var supported: Set<RecoveryKind> = []
    private(set) var performed: [RecoveryKind] = []

    func perform(_ kind: RecoveryKind) {
        performed.append(kind)
    }
}

@MainActor
final class FakeDetailSaving: DetailSaving {
    private(set) var opened: [ItemKey] = []

    func openSave(for item: ItemKey, title: String) {
        opened.append(item)
    }
}

/// One page's fakes wired into `DetailServices`.
@MainActor
final class DetailHarness {
    let records: FakeDetailRecords
    let watch: FakeDetailWatch
    let playback: FakeDetailPlayback
    let navigator: FakeDetailNavigator
    let readiness: FakeDetailReadiness
    let recovery: FakeDetailRecovery
    let saving: FakeDetailSaving
    let services: DetailServices

    init(_ loads: [DetailRecordLoad], watch snapshot: DetailWatchSnapshot = DetailWatchSnapshot(availability: .ready),
         offersSave: Bool = false) {
        let records = FakeDetailRecords(loads)
        let watch = FakeDetailWatch(snapshot)
        let playback = FakeDetailPlayback()
        let navigator = FakeDetailNavigator()
        let readiness = FakeDetailReadiness()
        let recovery = FakeDetailRecovery()
        let saving = FakeDetailSaving()
        self.records = records
        self.watch = watch
        self.playback = playback
        self.navigator = navigator
        self.readiness = readiness
        self.recovery = recovery
        self.saving = saving
        services = DetailServices(records: records, watch: watch, playback: playback, navigator: navigator,
                                  readiness: readiness, recovery: recovery, saving: offersSave ? saving : nil,
                                  clock: FixedClock())
    }

    func model(_ item: ItemKey) -> DetailPageModel {
        DetailPageModel(item: item, services: services)
    }
}

/// Offline fixture records with UUID identities.
enum DetailFixtures {
    static let online = Readiness(networkActions: true, networkMessage: nil, substrate: true)

    static let movieKey = "00000000-0000-4000-8000-000000000001"
    static let seriesKey = "00000000-0000-4000-8000-000000000010"
    static let season1Key = "00000000-0000-4000-8000-000000000011"
    static let season2Key = "00000000-0000-4000-8000-000000000012"
    static let specialsKey = "00000000-0000-4000-8000-000000000013"

    static let movieItem = ItemKey(kind: .movie, media: movieKey, series: nil, library: nil)
    static let seriesItem = ItemKey(kind: .series, media: seriesKey, series: nil, library: nil)

    static let moviePoster = DetailImageRef(key: "movie-poster", role: .poster)
    static let movieBackdrop = DetailImageRef(key: "movie-backdrop", role: .backdrop)

    static let movie = DetailMovie(
        id: movieKey, title: "The Long Walk", tagline: "One road out.", overview: "A walk that does not end.",
        releaseDate: "2024-03-01", runtimeMinutes: 112, contentRating: "PG-13", voteAverage: 7.4,
        genres: ["Drama", "Thriller"], file: file(movieFileKey, "The Long Walk.mkv"), poster: moviePoster, backdrop: movieBackdrop,
        cast: [DetailCredit(id: "ada", name: "Ada Stone", role: "June", department: "Acting")])

    /// An episode key: group `8001`, then season and episode digits.
    static func episodeKey(_ season: UInt32, _ episode: UInt32) -> MediaKey {
        let digits = String(season * 100 + episode)
        return "00000000-0000-4000-8001-" + String(repeating: "0", count: 12 - digits.count) + digits
    }

    static func seasonKey(_ number: UInt32) -> MediaKey {
        switch number {
        case 0: specialsKey
        case 1: season1Key
        default: season2Key
        }
    }

    /// The movie's media file (not the movie's own identity).
    static let movieFileKey = "00000000-0000-4000-8002-000000000001"

    static func file(_ id: MediaKey, _ name: String) -> DetailPlaybackFile {
        DetailPlaybackFile(id: id, fileName: name, videoCodec: "h264", audioCodec: "dca", durationSeconds: 2_400)
    }

    /// An episode's media file: group `8003`, then season and episode digits.
    static func episodeFileKey(_ season: UInt32, _ episode: UInt32) -> MediaKey {
        let digits = String(season * 100 + episode)
        return "00000000-0000-4000-8003-" + String(repeating: "0", count: 12 - digits.count) + digits
    }

    static func episode(_ season: UInt32, _ number: UInt32, playable: Bool = true) -> DetailEpisode {
        DetailEpisode(id: episodeKey(season, number), series: seriesKey, season: seasonKey(season), seasonNumber: season,
                      episodeNumber: number, title: "Chapter \(number)",
                      file: playable ? file(episodeFileKey(season, number), "Chapter \(number).mkv") : nil,
                      still: DetailImageRef(key: "still-\(season)-\(number)", role: .still))
    }

    static func series(tmdb: Int64? = 1399) -> DetailSeries {
        DetailSeries(id: seriesKey, title: "Northern Line", overview: "Trains at night.", firstAirDate: "2019-09-01",
                     seasonCount: 2, episodeCount: 5, tmdbID: tmdb,
                     poster: DetailImageRef(key: "series-poster", role: .poster),
                     backdrop: DetailImageRef(key: "series-backdrop", role: .backdrop))
    }

    static let seasons = [
        DetailSeason(id: specialsKey, number: 0, title: "Specials"),
        DetailSeason(id: season2Key, number: 2, title: "Season 2"),
        DetailSeason(id: season1Key, number: 1, title: "Season 1"),
    ]

    static let seasonOneEpisodes = [episode(1, 1), episode(1, 2), episode(1, 3)]

    static let episodes = [episode(0, 1)] + seasonOneEpisodes + [episode(2, 1), episode(2, 2)]

    static func seriesRecord(tmdb: Int64? = 1399) -> DetailRecord {
        .series(series(tmdb: tmdb), seasons: seasons, episodes: .available(episodes))
    }

    /// Season 1 half watched: E1 and E2 done, E3 resumable at 10:00 and the
    /// server's next-up.
    static let seriesWatch = DetailWatchSnapshot(
        availability: .ready,
        progress: [episodeKey(1, 3): DetailProgress(positionSeconds: 600, durationSeconds: 2400)],
        series: DetailSeriesWatch(
            counts: DetailWatchCounts(watched: 2, total: 5, inProgress: 1),
            seasons: [1: DetailWatchCounts(watched: 2, total: 3, inProgress: 1), 2: DetailWatchCounts(watched: 0, total: 2)],
            episodes: [episodeKey(1, 1): .completed, episodeKey(1, 2): .completed, episodeKey(1, 3): .inProgress],
            nextUp: DetailNextUp(episode: episodeKey(1, 3), seasonNumber: 1, episodeNumber: 3, resumes: true)))

    static let movieInProgress = DetailWatchSnapshot(
        availability: .ready, progress: [movieKey: DetailProgress(positionSeconds: 754, durationSeconds: 3600)])
}
