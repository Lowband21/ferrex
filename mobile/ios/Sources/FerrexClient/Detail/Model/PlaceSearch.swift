import Foundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// Only titles the current detail page can already play. Episode summaries,
/// dialogue, and titles are deliberately absent from the preview controls.
struct PlaceSearch: Equatable, Sendable {
    struct Entry: Equatable, Sendable {
        let target: DetailPlayable
        let file: UUID
        let limit: UInt64?

        var number: String? {
            target.coordinates.map { "S\($0.season) E\($0.episode)" }
        }
    }

    struct Cursor: Equatable, Sendable {
        enum Pass: Equatable, Sendable { case episodes, moments, confirm }
        var pass: Pass
        var entry: Int
        var mark = 0
    }

    let entries: [Entry]
    let focus: Int
    let initial: Cursor

    init?(record: DetailRecord, primary: DetailAction, target: DetailPlayable, returning: Bool) {
        guard let file = UUID(uuidString: target.subject.file.id) else { return nil }
        let limit: UInt64?
        if primary.kind == .resume {
            guard case .recorded(let row) = target.progress, !row.pendingMutation,
                  (1_000...604_800_000).contains(row.positionMs) else { return nil }
            limit = row.positionMs
        } else {
            limit = nil
        }
        let current = Entry(target: target, file: file, limit: limit)
        let episodes: [DetailEpisode]
        let seriesPage: Bool
        switch record {
        case .series(_, _, .available(let all)): episodes = all; seriesPage = true
        case .episode(_, _, let siblings): episodes = siblings; seriesPage = false
        default: episodes = []; seriesPage = false
        }
        let browse = seriesPage && !returning && limit == nil
        guard let coordinates = target.coordinates, coordinates.season > 0, coordinates.episode > 0,
              let series = target.subject.series.flatMap(DetailKey.canonical) else {
            entries = [current]
            focus = 0
            initial = .init(pass: .moments, entry: 0)
            return
        }
        var seenMedia: Set<MediaKey> = [target.subject.media]
        var seenFiles: Set<UUID> = [file]
        var seenNumbers: Set<DetailEpisodeCoordinates> = [coordinates]
        var available = [current]
        for episode in episodes {
            let at = DetailEpisodeCoordinates(season: episode.seasonNumber, episode: episode.episodeNumber)
            guard at.season > 0, at.episode > 0,
                  browse || (at.season, at.episode) < (coordinates.season, coordinates.episode),
                  DetailKey.canonical(episode.series) == series,
                  episode.library.flatMap(DetailKey.canonical) == target.subject.library.flatMap(DetailKey.canonical),
                  let media = DetailKey.canonical(episode.id), let edition = episode.file,
                  let file = UUID(uuidString: edition.id), !seenMedia.contains(media),
                  !seenFiles.contains(file), !seenNumbers.contains(at) else { continue }
            seenMedia.insert(media)
            seenFiles.insert(file)
            seenNumbers.insert(at)
            let subject = DetailPlaybackSubject(media: media, kind: .episode, library: episode.library,
                                                file: edition, series: series)
            let playable = DetailPlayable(target: .media(media: media, progress: .absent), subject: subject,
                                          title: episode.title, coordinates: at, progress: .absent)
            available.append(Entry(target: playable, file: file, limit: nil))
        }
        available.sort {
            guard let lhs = $0.target.coordinates, let rhs = $1.target.coordinates else { return false }
            return (lhs.season, lhs.episode) < (rhs.season, rhs.episode)
        }
        guard let focus = available.firstIndex(of: current) else { return nil }
        self.focus = focus
        entries = available
        if browse && available.count > 1 {
            initial = .init(pass: .episodes, entry: 0)
        } else {
            // A series that ran on may have crossed an episode boundary.
            // An explicit episode page still begins on that episode.
            initial = .init(pass: .moments, entry: seriesPage ? max(0, focus - 1) : focus)
        }
    }

    func start(at anchor: StoryPlace?) -> Cursor {
        guard initial.pass == .moments, let anchor, let index = entries.firstIndex(where: { $0.file == anchor.file_id }),
              anchor.position_ms < (entries[index].limit ?? 604_800_000) else { return initial }
        return Cursor(pass: .moments, entry: index)
    }

    /// Automatic movement stops at the end of the active pass. Going into
    /// another episode from a moment requires a separate, deliberate tap.
    func next(_ cursor: Cursor, count: Int) -> Cursor? {
        switch cursor.pass {
        case .episodes where entries.indices.contains(cursor.entry + 1):
            return Cursor(pass: .episodes, entry: cursor.entry + 1)
        case .moments where cursor.mark + 1 < count:
            return Cursor(pass: .moments, entry: cursor.entry, mark: cursor.mark + 1)
        default: return nil
        }
    }

    /// Prepare a way back after a jump, without crossing episodes in a
    /// pass through moments. The next forward step always gets priority.
    func nearby(_ cursor: Cursor, count: Int) -> [Cursor] {
        guard cursor.pass != .confirm else { return [] }
        let first = next(cursor, count: count)
        let prior = cursor.pass == .episodes || cursor.mark > 0 ? earlier(cursor) : nil
        let second = first.flatMap { next($0, count: count) }
        let third = second.flatMap { next($0, count: count) }
        return [first, prior, second, third].compactMap { $0 }
    }

    /// A manual season jump visits one opening and stops. Search the
    /// already bounded list so a missing episode or season stays absent.
    func adjacentSeason(_ cursor: Cursor, forward: Bool) -> Cursor? {
        guard cursor.pass == .episodes, entries.indices.contains(cursor.entry),
              let here = entries[cursor.entry].target.coordinates?.season else { return nil }
        let nearby = forward
            ? entries.first(where: { ($0.target.coordinates?.season ?? here) > here })
            : entries.last(where: { ($0.target.coordinates?.season ?? here) < here })
        guard let season = nearby?.target.coordinates?.season,
              let index = entries.firstIndex(where: { $0.target.coordinates?.season == season }) else { return nil }
        return Cursor(pass: .episodes, entry: index)
    }

    func unfamiliar(_ cursor: Cursor) -> Cursor {
        if cursor.pass == .episodes {
            // Check the last familiar episode from the start. Never jump
            // straight to its ending, even when the next opening is new.
            return Cursor(pass: .moments, entry: max(0, cursor.entry - 1))
        }
        return Cursor(pass: .confirm, entry: cursor.entry, mark: max(0, cursor.mark - 1))
    }

    func earlier(_ cursor: Cursor) -> Cursor? {
        if cursor.mark > 0 {
            return Cursor(pass: cursor.pass, entry: cursor.entry, mark: cursor.mark - 1)
        }
        guard cursor.entry > 0 else { return nil }
        return Cursor(pass: cursor.pass == .episodes ? .episodes : .moments, entry: cursor.entry - 1)
    }
}
