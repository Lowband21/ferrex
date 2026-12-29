import FerrexPresentationCore
import FerrexPresentationFfi

/// A snapshot of the authorized series bundle, loaded once after admission.
/// Queue changes use the same Play intent and file admission as Detail.
struct PlayerEpisodeQueue: Sendable {
    struct Entry: Identifiable, Sendable {
        let subject: DetailPlaybackSubject
        let title: String
        let number: String
        var id: MediaKey { subject.media }
    }

    let entries: [Entry]
    var index: Int
    var profiled = false

    @MainActor
    static func load(_ current: DetailPlaybackSubject, records: any DetailRecordSource,
                     sequence: [String]? = nil) async -> Self? {
        guard current.kind == .episode, let series = current.series.flatMap(DetailKey.canonical),
              let library = current.library.flatMap(DetailKey.canonical) else { return nil }
        let key = ItemKey(kind: .series, media: series, series: nil, library: library)
        guard case .loaded(.series(let show, _, .available(let episodes)), _) = await records.record(for: key),
              !Task.isCancelled, DetailKey.canonical(show.id) == series,
              show.library.flatMap(DetailKey.canonical) == library else { return nil }
        return await build(episodes, current: current, series: series, library: library, sequence: sequence)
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
                                       number: "S\(episode.seasonNumber) E\(episode.episodeNumber)")))
        }
        // An incomplete bundle cannot silently bridge two visible episodes.
        if let sequence, items.count != sequence.count { return nil }
        let entries = items.sorted { $0.0 < $1.0 }.map(\.1)
        guard entries.count > 1, let index = entries.firstIndex(where: { $0.id == DetailKey.canonical(current.media) }),
              DetailKey.canonical(entries[index].subject.file.id) == DetailKey.canonical(current.file.id) else { return nil }
        return Self(entries: entries, index: index, profiled: sequence != nil)
    }
}
