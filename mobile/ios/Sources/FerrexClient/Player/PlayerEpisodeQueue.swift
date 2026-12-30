import FerrexPresentationCore
import FerrexPresentationFfi

/// Which episodes there are around the one that plays. Not to know them is not the end of a series.
enum PlayerEpisodeOrder: Sendable {
    /// They are still being read, or nobody has asked.
    case pending
    /// They could not be read, or not all that should be there were.
    case unknown
    /// This one stands in no order: a special, one that the viewer's own order leaves out, or one that came from a room
    /// without its series. Nothing follows it, and that is no end either.
    case apart(CutEpisode?, series: String)
    case known(PlayerEpisodeQueue)
}

/// A snapshot of the authorized series bundle, loaded once after admission.
/// Queue changes use the same Play intent and file admission as Detail.
struct PlayerEpisodeQueue: Sendable {
    struct Entry: Identifiable, Sendable {
        let subject: DetailPlaybackSubject
        let title: String
        let season: UInt32
        let episode: UInt32
        var number: String { "S\(season) E\(episode)" }
        var id: MediaKey { subject.media }

        func request(_ start: StartRequest, caller: CallerToken) -> DetailPlayRequest {
            DetailPlayRequest(target: .media(media: id, progress: .absent), subject: subject, start: start, mpv: false,
                              caller: caller, title: title)
        }
    }

    let entries: [Entry]
    var index: Int
    var profiled = false
    /// The name of the series.
    var series = ""
    /// Only the viewer goes on after these.
    var stops: Set<MediaKey> = []
    /// The last episode of a series that is over, if its own metadata says so.
    var finale: MediaKey?

    /// The first one after this in another file. A file can hold several episodes, and they have all been seen then.
    var nextIndex: Int? {
        entries.indices.dropFirst(index + 1).first { entries[$0].subject.file.id != entries[index].subject.file.id }
    }
    var next: Entry? { nextIndex.map { entries[$0] } }
    /// What has been seen once this file is over.
    private var seen: ArraySlice<Entry> { entries[index..<(nextIndex ?? entries.count)] }
    var stopsHere: Bool { seen.contains { stops.contains($0.id) } }
    var endsSeries: Bool { seen.contains { $0.id == finale } }

    @MainActor
    static func load(_ current: DetailPlaybackSubject, records: any DetailRecordSource,
                     sequence: [String]? = nil, stops: [String] = []) async -> PlayerEpisodeOrder {
        guard current.kind == .episode, let playing = DetailKey.canonical(current.media),
              let library = current.library.flatMap(DetailKey.canonical) else { return .unknown }
        guard let series = current.series.flatMap(DetailKey.canonical) else { return .apart(nil, series: "") }
        let key = ItemKey(kind: .series, media: series, series: nil, library: library)
        guard case .loaded(.series(let show, let seasons, .available(let episodes)), _) = await records.record(for: key),
              !Task.isCancelled, DetailKey.canonical(show.id) == series,
              show.library.flatMap(DetailKey.canonical) == library else { return .unknown }
        if let own = episodes.first(where: { DetailKey.canonical($0.id) == playing }),
           own.file.flatMap({ DetailKey.canonical($0.id) }) == DetailKey.canonical(current.file.id),
           sequence.map({ order in !order.contains { DetailKey.canonical($0) == playing } }) ?? (own.seasonNumber == 0) {
            return .apart(CutEpisode(season: own.seasonNumber, number: own.episodeNumber), series: show.title)
        }
        guard var queue = await build(episodes, current: current, series: series, library: library, sequence: sequence)
        else { return .unknown }
        queue.series = show.title
        queue.stops = sequence == nil ? gaps(queue.entries) : Set(stops.compactMap(DetailKey.canonical))
        queue.finale = finale(of: show, seasons: seasons, episodes: episodes, last: queue.entries.last)
        return .known(queue)
    }

    /// Where the server sends no order it also sends no stops. Its own rule: a number is missing next.
    private static func gaps(_ entries: [Entry]) -> Set<MediaKey> {
        Set(zip(entries, entries.dropFirst()).compactMap { one, next in
            one.season == next.season && next.episode - one.episode > 1 ? one.id : nil
        })
    }

    static func build(_ episodes: [DetailEpisode], current: DetailPlaybackSubject,
                      series: MediaKey, library: LibraryKey, sequence: [String]?) async -> Self? {
        var positions = [MediaKey: UInt64]()
        if let sequence {
            guard sequence.count <= 8192 else { return nil }
            for (index, value) in sequence.enumerated() {
                guard let id = DetailKey.canonical(value), positions[id] == nil else { return nil }
                positions[id] = UInt64(index)
            }
        }
        var seen = Set<MediaKey>()
        var items = [(UInt64, Entry)]()
        for episode in episodes {
            if Task.isCancelled { return nil }
            guard episode.playable, let file = episode.file, DetailKey.canonical(file.id) != nil,
                  DetailKey.canonical(episode.series) == series, episode.library.flatMap(DetailKey.canonical) == library,
                  let media = DetailKey.canonical(episode.id), seen.insert(media).inserted else { continue }
            let order = sequence == nil
                ? seriesEpisodeOrderKey(seasonNumber: episode.seasonNumber,
                                        episodeNumber: episode.episodeNumber, playable: true)
                : positions[media]
            guard let order else { continue }
            let subject = DetailPlaybackSubject(media: media, kind: .episode, library: library, file: file, series: series)
            items.append((order, Entry(subject: subject, title: episode.title,
                                       season: episode.seasonNumber, episode: episode.episodeNumber)))
        }
        // An incomplete bundle cannot silently bridge two visible episodes.
        if let sequence, items.count != sequence.count { return nil }
        let entries = items.sorted { $0.0 < $1.0 }.map(\.1)
        guard let index = entries.firstIndex(where: { $0.id == DetailKey.canonical(current.media) }),
              DetailKey.canonical(entries[index].subject.file.id) == DetailKey.canonical(current.file.id) else { return nil }
        return Self(entries: entries, index: index, profiled: sequence != nil)
    }

    /// The series has ended, nothing of it aired later, and its season has no more. Whatever is missing, the viewer has
    /// only caught up with this library.
    private static func finale(of show: DetailSeries, seasons: [DetailSeason], episodes: [DetailEpisode],
                               last: Entry?) -> MediaKey? {
        guard let last, last.season > 0, show.status == "Ended", !show.inProduction, let aired = show.lastAirDate,
              episodes.first(where: { DetailKey.canonical($0.id) == last.id })?.airDate == aired,
              seasons.first(where: { $0.number == last.season })?.episodeCount == Int(last.episode) else { return nil }
        return last.id
    }
}
