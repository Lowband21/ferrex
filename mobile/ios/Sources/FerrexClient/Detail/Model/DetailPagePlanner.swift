import Foundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// What one projection of a page reads.
struct DetailPlanInput: Hashable, Sendable {
    var item: ItemKey
    var record: DetailRecord
    var freshness: DetailFreshness = .fresh
    var watch: DetailWatchSnapshot = DetailWatchSnapshot()
    var readiness: Readiness
    /// Recovery the host can carry out besides Back and Retry, which every
    /// page offers.
    var recovery: Set<RecoveryKind> = []
    /// Collection save is available (movies and series only).
    var canSave: Bool = false
    /// The series page's stored season and episode selection.
    var selection: SeriesSelection? = nil
}

/// Maps a record and what the host knows into the facts Rust projects
/// (`DetailFacts`, D10-D13) and the host content around them: the iOS twin of
/// Android's `DetailPageMapper` (DetailPageModels.kt).
///
/// Every decision is a shared Rust call: resume and watched (`startChoice`,
/// `episodeWatch`), the next episode (`nextEpisodeWindow`), season order and
/// labels (`seasonOrder`, `seasonLabel`), episode play labels
/// (`episodePlayLabel`), badges (`watchBadge`) and parent controls
/// (`detailParentActions`). Seconds become milliseconds only through
/// `progressRowFromSeconds`.
enum DetailPagePlanner {
    /// The server's resume thresholds (D9), until a response carries them.
    static let policy = serverResumePolicy()
    /// The most cards one credit or related rail shows.
    static let railLimit = 50
    /// Recovery in a stable order, so equal inputs give equal facts.
    private static let recoveryOrder: [RecoveryKind] = [
        .back, .retryCache, .clearSelectedCache, .clearAllCache, .changeServer, .resetConnection, .diagnostics, .home,
    ]

    static func plan(_ input: DetailPlanInput) -> DetailPlan {
        switch input.record {
        case .movie(let movie): moviePlan(movie, input)
        case .series(let series, let seasons, let episodes): seriesPlan(series, seasons, episodes, input)
        case .season(let season, let series, let episodes): seasonPlan(season, series, episodes, input)
        case .episode(let episode, let series, let siblings): episodePlan(episode, series, siblings, input)
        case .missing(let title, let message): missingPlan(title, message, input)
        }
    }

    // MARK: Movie

    private static func moviePlan(_ movie: DetailMovie, _ input: DetailPlanInput) -> DetailPlan {
        let key = DetailKey.canonical(movie.id)
        let progress = key.flatMap { input.watch.progress[$0] }
        let fact = itemFact(progress, watched: nil, input.watch.availability)
        let rails = [
            creditRail(.cast, "Cast", movie.cast),
            creditRail(.crew, "Crew", movie.crew),
            relatedRail(.recommendations, "Recommendations", movie.recommendations),
            relatedRail(.similar, "Similar", movie.similar),
        ]
        let playable = movie.playable ? key : nil
        var targets = DetailPlayTargets()
        if let playable, let subject = subject(movie, playable) {
            targets.item = DetailPlayable(target: .media(media: playable, progress: fact), subject: subject,
                                          title: movie.title, coordinates: nil, progress: fact)
        }
        let facts = pageFacts(.movie, .item(progress: fact, playable: playable != nil),
                          watch: mediaWatch(progress, watched: nil, input.watch), rails: rails, input)
        let content = DetailContent(
            kind: .movie, title: movie.title, subtitle: movie.tagline, overview: movie.overview,
            hero: hero(backdrop: movie.backdrop, poster: movie.poster),
            metadata: compact([year(movie.releaseDate), minutes(movie.runtimeMinutes), movie.contentRating.map(plain),
                               rating(movie.voteAverage)]),
            genres: movie.genres,
            facts: compact([factItem("Status", movie.status), factItem("Release date", movie.releaseDate),
                            factItem("File", movie.fileName), factItem("TMDB", movie.tmdbID.map(String.init))]),
            rails: rails, parents: [], seasons: nil, notices: notices(input), aggregateWatch: nil, missingMessage: nil)
        return DetailPlan(content: content, facts: facts, targets: targets,
                          watchTarget: input.watch.reviewed.map(DetailWatchTarget.reviewed) ?? key.map { .media($0, kind: .movie) })
    }

    // MARK: Series

    private static func seriesPlan(_ series: DetailSeries, _ seasons: [DetailSeason], _ availability: DetailEpisodes,
                                   _ input: DetailPlanInput) -> DetailPlan {
        let seriesKey = DetailKey.canonical(series.id)
        let seriesItem = seriesKey.map { ItemKey(kind: .series, media: $0, series: nil, library: series.library) }
        let snapshot = input.watch
        let seriesWatch = snapshot.series
        let episodes: [DetailEpisode]
        let episodesMessage: String?
        switch availability {
        case .available(let list):
            episodes = list
            episodesMessage = nil
        case .unavailable(let message):
            episodes = []
            episodesMessage = message
        }
        let all = keyed(episodes)
        let playable = all.filter { $0.episode.playable }

        // Series Play (D7, D10): the server's next-up wins when the page has a
        // playable file for it (by key, else by season and episode number, as
        // Android resolves it against the playable rows), else Rust's pick over
        // the playable episodes in canonical order.
        let server: EpisodeRow? = seriesWatch?.nextUp.flatMap { up in
            let match = DetailKey.canonical(up.episode).flatMap { key in playable.first(where: { $0.key == key }) }
                ?? playable.first(where: {
                    $0.episode.seasonNumber == up.seasonNumber && $0.episode.episodeNumber == up.episodeNumber
                })
            return match.map {
                EpisodeRow(seasonNumber: up.seasonNumber, episodeNumber: up.episodeNumber, media: $0.key,
                           watch: up.resumes ? .inProgress : .unwatched)
            }
        }
        let nextKey = nextEpisode(rows(playable, snapshot), server: server)
        let first = playable.first(where: { $0.episode.seasonNumber != 0 })
        let resumeNext = seriesWatch?.nextUp?.resumes == true && server?.media == nextKey
        let nextFact: ProgressFact? = nextKey.map { (key: MediaKey) -> ProgressFact in
            guard resumeNext else { return .absent }
            if let progress = snapshot.progress[key], case .resume = startChoice(fact: progress.fact, policy: policy) {
                return progress.fact
            }
            return .unread
        }
        var targets = DetailPlayTargets()
        if let nextKey, let nextFact, let episode = all.first(where: { $0.key == nextKey })?.episode,
           let subject = subject(episode, nextKey) {
            let place = DetailEpisodeCoordinates(season: episode.seasonNumber, episode: episode.episodeNumber)
            targets.next = DetailPlayable(target: .media(media: nextKey, progress: nextFact), subject: subject,
                                          title: episode.title, coordinates: place, progress: nextFact)
        }
        if let first, let subject = subject(first.episode, first.key) {
            let fact = episodeFact(first.key, snapshot)
            targets.first = DetailPlayable(target: .media(media: first.key, progress: fact), subject: subject,
                                           title: first.episode.title, coordinates: coordinates(first.episode), progress: fact)
        }

        // The selected season: stored selection, else the next episode's
        // season, else the first regular season (Specials sort last).
        let ordered = seasons.sorted {
            (seasonOrder(number: $0.number), $0.number) < (seasonOrder(number: $1.number), $1.number)
        }
        let stored = input.selection.flatMap { DetailKey.canonical($0.season) }
        let nextSeason = targets.next?.coordinates?.season
        let selectedSeason = ordered.first(where: { stored != nil && DetailKey.canonical($0.id) == stored })
            ?? ordered.first(where: { nextSeason != nil && $0.number == nextSeason })
            ?? ordered.first(where: { $0.number != 0 })
            ?? ordered.first
        let seasonNumber = selectedSeason?.number ?? nextSeason
            ?? all.first(where: { $0.episode.seasonNumber != 0 })?.episode.seasonNumber ?? all.first?.episode.seasonNumber
        let seasonEpisodes = episodes.filter { $0.seasonNumber == seasonNumber }.sorted { $0.episodeNumber < $1.episodeNumber }
        let seasonKeys = Set(seasonEpisodes.compactMap { DetailKey.canonical($0.id) })
        let storedEpisode = input.selection?.episode.flatMap { DetailKey.canonical($0) }
        let selectedEpisode = storedEpisode.flatMap { seasonKeys.contains($0) ? $0 : nil }
            ?? nextKey.flatMap { seasonKeys.contains($0) ? $0 : nil }

        let episodesRail: DetailRail
        if let episodesMessage {
            episodesRail = DetailRail(kind: .episodes, title: "Episodes", card: .still,
                                      state: .unavailable(message: episodesMessage), items: [])
        } else if seasonEpisodes.isEmpty {
            episodesRail = DetailRail(kind: .episodes, title: "Episodes", card: .still,
                                      state: .empty(message: "No episodes for this season yet."), items: [])
        } else {
            episodesRail = DetailRail(kind: .episodes, title: "Episodes", card: .still, state: .available,
                                      items: seasonEpisodes.map { episode in
                episodeItem(episode, series: seriesItem, sibling: false,
                            selected: DetailKey.canonical(episode.id) == selectedEpisode, input)
            })
        }
        let rails = [
            seasonsRail(ordered, seriesWatch),
            episodesRail,
            creditRail(.cast, "Cast", series.cast),
            guestRail(episodes),
            creditRail(.crew, "Crew", series.crew),
            relatedRail(.recommendations, "Recommendations", series.recommendations),
            relatedRail(.similar, "Similar", series.similar),
        ]

        // D12 as on a season page: until the watch read answers, Play says it is
        // checking progress rather than offering the first episode from the start.
        let progress: EpisodeProgress
        switch snapshot.availability {
        case .ready: progress = .ready
        case .loading: progress = .loading
        case .unavailable(let message): progress = .unavailable(message: message)
        }
        let facts = pageFacts(.series, .episodes(next: nextFact, nextIsFirst: nextKey != nil && nextKey == first?.key,
                                             hasFirst: first != nil, serverResume: resumeNext,
                                             completed: seriesWatch?.counts.completed ?? false, progress: progress),
                          watch: aggregateWatch(series, counts: seriesWatch?.counts, snapshot), rails: rails, input)
        let content = DetailContent(
            kind: .series, title: series.title, subtitle: series.tagline, overview: series.overview,
            hero: hero(backdrop: series.backdrop, poster: series.poster),
            metadata: compact([year(series.firstAirDate), count(series.seasonCount, "season"),
                               count(series.episodeCount, "episode"), series.contentRating.map(plain),
                               rating(series.voteAverage)]),
            genres: series.genres,
            facts: compact([factItem("Status", series.status), factItem("First aired", series.firstAirDate),
                            factItem("Last aired", series.lastAirDate),
                            factItem("Production", series.inProduction ? "In production" : "Ended"),
                            factItem("TMDB", series.tmdbID.map(String.init))]),
            rails: rails, parents: [],
            seasons: selectedSeason.flatMap { season in
                seasonSelector(ordered, selected: season, episodes: seasonEpisodes, seriesWatch: seriesWatch, input)
            },
            notices: notices(input, episodes: episodesMessage),
            aggregateWatch: seriesSummary(series, seriesWatch?.counts), missingMessage: nil)
        return DetailPlan(content: content, facts: facts, targets: targets,
                          watchTarget: seriesKey.map { DetailWatchTarget.series($0) })
    }

    private static func seasonsRail(_ seasons: [DetailSeason], _ watch: DetailSeriesWatch?) -> DetailRail {
        guard !seasons.isEmpty else {
            return DetailRail(kind: .seasons, title: "Seasons", card: .poster,
                              state: .empty(message: "No seasons for this series yet."), items: [])
        }
        return DetailRail(kind: .seasons, title: "Seasons", card: .poster, state: .available, items: seasons.map { season in
            let counts = watch?.seasons[season.number]
            return DetailRailItem(
                id: season.id, title: seasonLabel(number: season.number),
                subtitle: seasonSubtitle(season, counts), badge: counts.flatMap(badge),
                progress: counts.flatMap(share), art: season.poster,
                destination: DetailKey.canonical(season.id).map { DetailRailDestination.season($0) } ?? .inert)
        })
    }

    /// The selected season's chips and its own Play: the next episode of that
    /// season by Rust's rule, else its first Special.
    private static func seasonSelector(_ seasons: [DetailSeason], selected: DetailSeason, episodes: [DetailEpisode],
                                       seriesWatch: DetailSeriesWatch?, _ input: DetailPlanInput) -> DetailSeasonSelector? {
        guard let selectedKey = DetailKey.canonical(selected.id) else { return nil }
        let playable = keyed(episodes).filter { $0.episode.playable }
        let pick = nextEpisode(rows(playable, input.watch), server: nil)
        let target = pick.flatMap { key in playable.first(where: { $0.key == key }) }
            ?? playable.first(where: { $0.episode.seasonNumber == 0 })
        let fact = target.map { episodeFact($0.key, input.watch) } ?? .absent
        let playableTarget = target.flatMap { target in
            subject(target.episode, target.key).map {
                DetailPlayable(target: .media(media: target.key, progress: fact), subject: $0, title: target.episode.title,
                               coordinates: coordinates(target.episode), progress: fact)
            }
        }
        let chips = seasons.compactMap { season -> DetailSeasonChip? in
            guard let key = DetailKey.canonical(season.id) else { return nil }
            return DetailSeasonChip(id: key, label: seasonLabel(number: season.number),
                                    badge: seriesWatch?.seasons[season.number].flatMap(badge), selected: key == selectedKey)
        }
        let facts = DetailFacts(kind: .season, playback: .item(progress: fact, playable: target != nil), watch: nil,
                                save: nil, readiness: input.readiness, policy: policy, mpv: false, recovery: [], sections: [])
        return DetailSeasonSelector(seasons: chips, selected: selectedKey, selectedLabel: seasonLabel(number: selected.number),
                                    facts: facts, playable: playableTarget)
    }

    // MARK: Season

    private static func seasonPlan(_ season: DetailSeason, _ series: DetailSeries?, _ episodes: [DetailEpisode],
                                   _ input: DetailPlanInput) -> DetailPlan {
        let snapshot = input.watch
        let seasonKey = DetailKey.canonical(season.id)
        let seriesKey = series.flatMap { DetailKey.canonical($0.id) }
            ?? episodes.lazy.compactMap { DetailKey.canonical($0.series) }.first
        let seriesItem = seriesKey.map { ItemKey(kind: .series, media: $0, series: nil, library: series?.library) }
        let ordered = episodes.sorted { ($0.seasonNumber, $0.episodeNumber) < ($1.seasonNumber, $1.episodeNumber) }
        let playable = keyed(ordered).filter { $0.episode.playable }
        // D12: Play waits for the season's progress, and plays from the
        // beginning when it could not be read.
        let progress: EpisodeProgress
        switch snapshot.availability {
        case .ready: progress = .ready
        case .loading: progress = .loading
        case .unavailable(let message): progress = .unavailable(message: message)
        }
        let first = playable.first
        var chosen: Keyed?
        if progress == .ready {
            let pick = nextEpisode(rows(playable, snapshot), server: nil)
            chosen = pick.flatMap { key in playable.first(where: { $0.key == key }) } ?? playable.first(where: { $0.episode.seasonNumber == 0 })
        }
        var targets = DetailPlayTargets()
        if let chosen, let subject = subject(chosen.episode, chosen.key) {
            let fact = episodeFact(chosen.key, snapshot)
            targets.next = DetailPlayable(target: .media(media: chosen.key, progress: fact), subject: subject,
                                          title: chosen.episode.title, coordinates: coordinates(chosen.episode), progress: fact)
        }
        if let first, let subject = subject(first.episode, first.key) {
            let fact = episodeFact(first.key, snapshot)
            targets.first = DetailPlayable(target: .media(media: first.key, progress: fact), subject: subject,
                                           title: first.episode.title, coordinates: coordinates(first.episode), progress: fact)
        }
        let missing = ordered.isEmpty ? "No episodes are cached for this season. Retry to refresh the series." : nil
        let rail: DetailRail
        if let missing {
            rail = DetailRail(kind: .episodes, title: "Episodes", card: .still, state: .unavailable(message: missing), items: [])
        } else {
            rail = DetailRail(kind: .episodes, title: "Episodes", card: .still, state: .available, items: ordered.map {
                episodeItem($0, series: seriesItem, sibling: false, selected: false, input)
            })
        }
        let counts = snapshot.series?.seasons[season.number]
        let facts = pageFacts(.season, .episodes(next: targets.next?.progress, nextIsFirst: chosen != nil && chosen?.key == first?.key,
                                             hasFirst: first != nil, serverResume: false,
                                             completed: counts?.completed ?? false, progress: progress),
                          watch: aggregateWatch(series, counts: counts, snapshot), rails: [rail], input)
        var parents: [DetailParentLink] = []
        if let seriesItem, let seasonKey {
            parents = detailParentActions(facts: DetailParents(series: seriesItem.media, seriesTitle: series?.title ?? "Series",
                                                               season: seasonKey, seasonNumber: season.number, episode: nil))
                .prefix(1).map { DetailParentLink(label: $0.label.en, series: seriesItem, selection: $0.selection) }
        }
        let content = DetailContent(
            kind: .season, title: season.title, subtitle: series?.title, overview: season.overview,
            hero: DetailHero(backdrop: series?.backdrop ?? season.backdrop, poster: season.poster ?? series?.poster),
            metadata: compact([year(season.airDate), count(season.episodeCount, "episode"), minutes(season.runtimeMinutes),
                               counts.flatMap(badge).map { DetailMetadataItem(label: $0, tone: .accent) }]),
            genres: [],
            facts: compact([factItem("Season", String(season.number)), factItem("Air date", season.airDate),
                            factItem("Episodes", season.episodeCount.map(String.init))]),
            rails: [rail], parents: parents, seasons: nil, notices: notices(input, episodes: missing),
            aggregateWatch: counts.map(countsSummary), missingMessage: nil)
        return DetailPlan(content: content, facts: facts, targets: targets,
                          watchTarget: seasonKey.flatMap { season in seriesKey.map { DetailWatchTarget.season(season, series: $0) } })
    }

    // MARK: Episode

    private static func episodePlan(_ episode: DetailEpisode, _ series: DetailSeries?, _ siblings: [DetailEpisode],
                                    _ input: DetailPlanInput) -> DetailPlan {
        let snapshot = input.watch
        let key = DetailKey.canonical(episode.id)
        let seriesKey = DetailKey.canonical(episode.series) ?? series.flatMap { DetailKey.canonical($0.id) }
        let seriesItem = seriesKey.map { ItemKey(kind: .series, media: $0, series: nil, library: series?.library ?? episode.library) }
        let progress = key.flatMap { snapshot.progress[$0] }
        let state = key.flatMap { snapshot.series?.episodes[$0] }
        let watched = progress?.completed ?? state.map { $0 == .completed }
        let fact = itemFact(progress, watched: watched, snapshot.availability)
        let playable = episode.playable ? key : nil
        var targets = DetailPlayTargets()
        if let playable, let subject = subject(episode, playable) {
            targets.item = DetailPlayable(target: .media(media: playable, progress: fact), subject: subject,
                                          title: episode.title, coordinates: coordinates(episode), progress: fact)
        }
        let sameSeason = siblings.filter { $0.seasonNumber == episode.seasonNumber }.sorted { $0.episodeNumber < $1.episodeNumber }
        let siblingTitle = "More from \(seasonLabel(number: episode.seasonNumber))"
        let siblingRail = sameSeason.isEmpty
            ? DetailRail(kind: .siblingEpisodes, title: siblingTitle, card: .still,
                         state: .unavailable(message: "The season's other episodes are not available."), items: [])
            : DetailRail(kind: .siblingEpisodes, title: siblingTitle, card: .still, state: .available, items: sameSeason.map {
                episodeItem($0, series: seriesItem, sibling: true, selected: DetailKey.canonical($0.id) == key, input)
            })
        let rails = [
            siblingRail,
            creditRail(.cast, "Series cast", series?.cast ?? []),
            creditRail(.guestCast, "Guest stars", episode.guestStars),
            creditRail(.crew, "Crew", episode.crew),
        ]
        var parents: [DetailParentLink] = []
        if let seriesItem, let key, let seasonKey = episode.season.flatMap({ DetailKey.canonical($0) }) {
            parents = detailParentActions(facts: DetailParents(series: seriesItem.media, seriesTitle: series?.title ?? "Series",
                                                               season: seasonKey, seasonNumber: episode.seasonNumber, episode: key))
                .map { DetailParentLink(label: $0.label.en, series: seriesItem, selection: $0.selection) }
        }
        let code = "S\(episode.seasonNumber) E\(episode.episodeNumber)"
        let facts = pageFacts(.episode, .item(progress: fact, playable: playable != nil),
                          watch: mediaWatch(progress, watched: watched, snapshot), rails: rails, input)
        let content = DetailContent(
            kind: .episode, title: episode.title, subtitle: series.map { "\($0.title) • \(code)" } ?? code,
            overview: episode.overview,
            hero: DetailHero(backdrop: series?.backdrop, poster: episode.still ?? series?.poster, posterIsStill: episode.still != nil),
            metadata: compact([year(episode.airDate), minutes(episode.runtimeMinutes),
                               plain(seasonLabel(number: episode.seasonNumber)), plain("Episode \(episode.episodeNumber)")]),
            genres: [],
            facts: compact([factItem("Air date", episode.airDate), factItem("File", episode.fileName),
                            factItem("TMDB series", series?.tmdbID.map(String.init))]),
            rails: rails, parents: parents, seasons: nil, notices: notices(input), aggregateWatch: nil, missingMessage: nil)
        return DetailPlan(content: content, facts: facts, targets: targets,
                          watchTarget: snapshot.reviewed.map(DetailWatchTarget.reviewed) ?? key.map { .media($0, kind: .episode) })
    }

    // MARK: Missing

    private static func missingPlan(_ title: String, _ message: String, _ input: DetailPlanInput) -> DetailPlan {
        let facts = DetailFacts(kind: .missing, playback: .noPlayback, watch: nil, save: nil, readiness: input.readiness,
                                policy: policy, mpv: false, recovery: recoveryKinds(input), sections: [])
        let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
        let content = DetailContent(
            kind: .missing, title: title, subtitle: kindName(input.item.kind), overview: nil, hero: DetailHero(),
            metadata: [], genres: [], facts: [], rails: [], parents: [], seasons: nil, notices: notices(input),
            aggregateWatch: nil,
            missingMessage: trimmed.isEmpty ? "This item is unavailable. Retry details or go back." : trimmed)
        return DetailPlan(content: content, facts: facts, targets: DetailPlayTargets(), watchTarget: nil)
    }

    // MARK: Shared Rust decisions

    /// Rust's pick over `rows` (canonical order), the server's next-up first
    /// (D7), folded in windows of at most `windowMax()` rows (I3).
    static func nextEpisode(_ rows: [EpisodeRow], server: EpisodeRow?) -> MediaKey? {
        let window = max(Int(windowMax()), 1)
        var step = nextEpisodeWindow(scan: EpisodeScan(server: server, inProgress: nil, unwatched: nil, first: nil, read: 0),
                                     rows: [])
        var start = 0
        while !step.settled && start < rows.count {
            let end = min(start + window, rows.count)
            step = nextEpisodeWindow(scan: step.scan, rows: Array(rows[start..<end]))
            start = end
        }
        return step.next
    }

    /// An episode's Play label (`Play S1 E2`, `Resume S1 E2 · 12:34`) under
    /// the shared resume rule.
    static func episodeLabel(_ fact: ProgressFact, _ coordinates: DetailEpisodeCoordinates) -> String {
        switch startChoice(fact: fact, policy: policy) {
        case .resume(let positionMs):
            episodePlayLabel(resume: true, season: coordinates.season, episode: coordinates.episode, positionMs: positionMs)
        case .beginning:
            episodePlayLabel(resume: false, season: coordinates.season, episode: coordinates.episode, positionMs: nil)
        }
    }

    private struct Keyed {
        let episode: DetailEpisode
        let key: MediaKey
    }

    /// Episodes with UUID identities, in canonical (season, episode) order.
    private static func keyed(_ episodes: [DetailEpisode]) -> [Keyed] {
        episodes.compactMap { episode in DetailKey.canonical(episode.id).map { Keyed(episode: episode, key: $0) } }
            .sorted { ($0.episode.seasonNumber, $0.episode.episodeNumber) < ($1.episode.seasonNumber, $1.episode.episodeNumber) }
    }

    private static func rows(_ episodes: [Keyed], _ snapshot: DetailWatchSnapshot) -> [EpisodeRow] {
        episodes.map {
            EpisodeRow(seasonNumber: $0.episode.seasonNumber, episodeNumber: $0.episode.episodeNumber, media: $0.key,
                       watch: episodeState($0.key, snapshot))
        }
    }

    /// The server's per-episode state, else Rust's reading of the saved progress.
    private static func episodeState(_ key: MediaKey, _ snapshot: DetailWatchSnapshot) -> EpisodeWatch {
        if let state = snapshot.series?.episodes[key] { return state }
        if let progress = snapshot.progress[key] { return episodeWatch(fact: progress.fact, policy: policy) }
        return .unwatched
    }

    private static func episodeFact(_ key: MediaKey, _ snapshot: DetailWatchSnapshot) -> ProgressFact {
        let progress = snapshot.progress[key]
        return itemFact(progress, watched: progress?.completed ?? snapshot.series?.episodes[key].map { $0 == .completed },
                        snapshot.availability)
    }

    /// Recorded progress, a server-side watched mark, none, or not read yet.
    private static func itemFact(_ progress: DetailProgress?, watched: Bool?, _ availability: DetailWatchAvailability) -> ProgressFact {
        if let progress { return progress.fact }
        if watched == true {
            return .recorded(row: progressRowFromSeconds(positionSeconds: 0, durationSeconds: 0, completed: true,
                                                         pendingMutation: false))
        }
        return availability == .ready ? .absent : .unread
    }

    /// Movie and episode watch facts (D11). The toggle needs a settled record.
    private static func mediaWatch(_ progress: DetailProgress?, watched: Bool?, _ snapshot: DetailWatchSnapshot) -> WatchFacts {
        // A global manual mark is independent of ordinary resume progress.
        let watched = snapshot.reviewed?.target.isWatched ?? watched
        let knowledge: WatchKnowledge
        if let progress {
            knowledge = .known(watched: watched ?? progress.completed, serverProgress: progress.serverState)
        } else if let watched {
            knowledge = .known(watched: watched, serverProgress: false)
        } else {
            switch snapshot.availability {
            case .ready: knowledge = .known(watched: false, serverProgress: false)
            case .loading: knowledge = .loading
            case .unavailable: knowledge = .unavailable
            }
        }
        var known = false
        if case .known = knowledge { known = true }
        return WatchFacts(knowledge: knowledge, pending: snapshot.pending || progress?.pendingMutation == true,
                          manual: snapshot.manual && known, clear: snapshot.clear, undo: snapshot.undo,
                          failedWrite: snapshot.failedWrite)
    }

    /// Series and season watch facts; the server keys them by TMDB id (WATCH-02).
    private static func aggregateWatch(_ series: DetailSeries?, counts: DetailWatchCounts?, _ snapshot: DetailWatchSnapshot) -> WatchFacts? {
        guard series?.tmdbID != nil else { return nil }
        let knowledge: WatchKnowledge
        if let counts {
            knowledge = .partial(watched: counts.watched, total: counts.total, inProgress: counts.inProgress)
        } else if snapshot.availability == .loading {
            knowledge = .loading
        } else {
            knowledge = .unavailable
        }
        return WatchFacts(knowledge: knowledge, pending: snapshot.pending, manual: counts != nil && snapshot.bulk,
                          clear: false, undo: false, failedWrite: false)
    }

    private static func pageFacts(_ kind: DetailKind, _ playback: PlaybackFacts, watch: WatchFacts?, rails: [DetailRail],
                              _ input: DetailPlanInput) -> DetailFacts {
        DetailFacts(kind: kind, playback: playback, watch: watch,
                    save: input.canSave && (kind == .movie || kind == .series) ? SaveFacts(networkGated: true) : nil,
                    readiness: input.readiness, policy: policy, mpv: false, recovery: recoveryKinds(input),
                    sections: rails.map(\.section))
    }

    private static func recoveryKinds(_ input: DetailPlanInput) -> [RecoveryKind] {
        recoveryOrder.filter { $0 == .back || $0 == .retryCache || input.recovery.contains($0) }
    }

    // MARK: Rails

    private static func episodeItem(_ episode: DetailEpisode, series: ItemKey?, sibling: Bool, selected: Bool,
                                    _ input: DetailPlanInput) -> DetailRailItem {
        let snapshot = input.watch
        let key = DetailKey.canonical(episode.id)
        let progress = key.flatMap { snapshot.progress[$0] }
        let state = key.flatMap { snapshot.series?.episodes[$0] }
        let watched = progress?.completed ?? (state == .completed)
        let ratio = progress.flatMap(watchedShare) ?? (state == .completed ? 1 : nil)
        // The server's in-progress state counts too (watched on another device),
        // as Android falls back to the server status.
        let inProgress = !watched && ((ratio ?? 0) > 0 || state == .inProgress)
        let fact = itemFact(progress, watched: watched ? true : nil, snapshot.availability)
        var play: DetailPlayable?
        var label: String?
        if let key, let subject = subject(episode, key) {
            let place = coordinates(episode)
            play = DetailPlayable(target: .media(media: key, progress: fact), subject: subject, title: episode.title,
                                  coordinates: place, progress: fact)
            label = episodeLabel(fact, place)
        }
        var destination = DetailRailDestination.inert
        if let key {
            let link = DetailEpisodeLink(
                item: ItemKey(kind: .episode, media: key, series: series?.media, library: episode.library),
                series: series,
                selection: episode.season.flatMap { DetailKey.canonical($0) }.map { SeriesSelection(season: $0, episode: key) })
            destination = sibling ? .sibling(link) : .episode(link)
        }
        return DetailRailItem(
            id: episode.id, title: "S\(episode.seasonNumber) E\(episode.episodeNumber): \(episode.title)",
            subtitle: episode.overview ?? episode.airDate,
            badge: watchBadge(watched: watched ? 1 : 0, total: 1, inProgress: inProgress ? 1 : 0),
            progress: ratio, art: episode.still, destination: destination, play: play, playLabel: label, selected: selected)
    }

    private static func creditRail(_ kind: SectionKind, _ title: String, _ credits: [DetailCredit]) -> DetailRail {
        guard !credits.isEmpty else {
            return DetailRail(kind: kind, title: title, card: .profile, state: .unavailable(message: "No \(title.lowercased()) listed."),
                              items: [])
        }
        return DetailRail(kind: kind, title: title, card: .profile, state: .available,
                          items: credits.prefix(railLimit).enumerated().map { index, credit in
            DetailRailItem(id: "\(index):\(credit.id)", title: credit.name, subtitle: credit.role, badge: credit.department,
                           art: credit.profile)
        })
    }

    /// A series' guest stars across its episodes, each with its episode.
    private static func guestRail(_ episodes: [DetailEpisode]) -> DetailRail {
        let guests = episodes.flatMap { episode in episode.guestStars.map { (episode, $0) } }
        guard !guests.isEmpty else {
            return DetailRail(kind: .guestCast, title: "Episode guests", card: .profile,
                              state: .unavailable(message: "No episode guests listed."), items: [])
        }
        return DetailRail(kind: .guestCast, title: "Episode guests", card: .profile, state: .available,
                          items: guests.prefix(railLimit).enumerated().map { index, pair in
            let (episode, credit) = pair
            return DetailRailItem(
                id: "\(index):\(episode.id):\(credit.id)", title: credit.name,
                subtitle: [credit.role, "S\(episode.seasonNumber) E\(episode.episodeNumber)"].compactMap { $0 }.joined(separator: " • "),
                badge: credit.department, art: credit.profile)
        })
    }

    private static func relatedRail(_ kind: SectionKind, _ title: String, _ titles: [DetailRelatedTitle]) -> DetailRail {
        guard !titles.isEmpty else {
            return DetailRail(kind: kind, title: title, card: .text, state: .unavailable(message: "No \(title.lowercased()) listed."),
                              items: [])
        }
        return DetailRail(kind: kind, title: title, card: .text, state: .available,
                          items: titles.prefix(railLimit).enumerated().map { index, related in
            let tmdb = related.tmdbID.map { "TMDB \($0)" }
            return DetailRailItem(id: "\(index):\(related.tmdbID.map(String.init) ?? related.title ?? "")",
                                  title: related.title ?? tmdb ?? "Untitled title", subtitle: related.title == nil ? nil : tmdb)
        })
    }

    // MARK: Host copy

    private static func notices(_ input: DetailPlanInput, episodes: String? = nil) -> [DetailNotice] {
        var notices: [DetailNotice] = []
        if let message = input.watch.writeNotice {
            notices.append(DetailNotice(id: "watch-write", title: "Watch history", message: message, retriesDetails: true))
        }
        switch input.freshness {
        case .fresh:
            break
        case .syncing:
            notices.append(DetailNotice(id: "freshness", title: "Syncing library",
                                        message: "Cached details stay shown while the library refreshes.", retriesDetails: false))
        case .staleOffline(let message):
            notices.append(DetailNotice(id: "freshness", title: "Offline details", message: message, retriesDetails: true))
        case .failed(let message):
            notices.append(DetailNotice(id: "freshness", title: "Couldn't update details", message: message, retriesDetails: true))
        }
        if let episodes {
            notices.append(DetailNotice(id: "episodes", title: "Episodes unavailable", message: episodes, retriesDetails: true))
        }
        return notices
    }

    private static func seriesSummary(_ series: DetailSeries, _ counts: DetailWatchCounts?) -> DetailWatchSummary? {
        guard series.tmdbID != nil else {
            return DetailWatchSummary(message: "Series watch state needs a TMDB series id.", progress: nil, tone: .muted)
        }
        return counts.map(countsSummary)
    }

    private static func countsSummary(_ counts: DetailWatchCounts) -> DetailWatchSummary {
        if counts.completed {
            return DetailWatchSummary(message: "\(counts.watched) of \(counts.total) watched", progress: 1, tone: .success)
        }
        if counts.watched > 0 || counts.inProgress > 0 {
            let progress = share(counts)
            let tail = counts.inProgress > 0 ? " · \(counts.inProgress) in progress" : ""
            return DetailWatchSummary(message: "\(counts.watched) of \(counts.total) watched\(tail)", progress: progress, tone: .accent)
        }
        return DetailWatchSummary(message: "No episodes watched yet", progress: nil, tone: .muted)
    }

    private static func badge(_ counts: DetailWatchCounts) -> String? {
        watchBadge(watched: counts.watched, total: counts.total, inProgress: counts.inProgress)
    }

    /// A recorded position's share of a known duration.
    private static func watchedShare(_ progress: DetailProgress) -> Double? {
        guard progress.durationSeconds > 0, progress.positionSeconds.isFinite else { return nil }
        return min(max(progress.positionSeconds / progress.durationSeconds, 0), 1)
    }

    private static func share(_ counts: DetailWatchCounts) -> Double? {
        counts.total > 0 ? min(Double(counts.watched) / Double(counts.total), 1) : nil
    }

    private static func seasonSubtitle(_ season: DetailSeason, _ counts: DetailWatchCounts?) -> String {
        let parts = [(season.episodeCount ?? counts.map { Int($0.total) }).map { countLabel($0, "episode") },
                     season.airDate.flatMap(yearText), season.runtimeMinutes.map { "\($0) min" }].compactMap { $0 }
        return parts.isEmpty ? seasonLabel(number: season.number) : parts.joined(separator: " • ")
    }

    /// What a movie's Play starts: the movie and its file.
    private static func subject(_ movie: DetailMovie, _ key: MediaKey) -> DetailPlaybackSubject? {
        movie.file.map { DetailPlaybackSubject(media: key, kind: .movie, library: movie.library, file: $0) }
    }

    /// What an episode's Play starts: the episode and its file.
    private static func subject(_ episode: DetailEpisode, _ key: MediaKey) -> DetailPlaybackSubject? {
        episode.file.map { DetailPlaybackSubject(media: key, kind: .episode, library: episode.library, file: $0,
                                                 series: episode.series) }
    }

    private static func coordinates(_ episode: DetailEpisode) -> DetailEpisodeCoordinates {
        DetailEpisodeCoordinates(season: episode.seasonNumber, episode: episode.episodeNumber)
    }

    private static func hero(backdrop: DetailImageRef?, poster: DetailImageRef?) -> DetailHero {
        // The backdrop fills the stage; without one the poster does, alone.
        DetailHero(backdrop: backdrop ?? poster, poster: backdrop == nil ? nil : poster)
    }

    private static func kindName(_ kind: ItemKind) -> String {
        switch kind {
        case .movie: "Movie"
        case .series: "Series"
        case .season: "Season"
        case .episode: "Episode"
        }
    }

    private static func compact<T>(_ values: [T?]) -> [T] { values.compactMap { $0 } }

    private static func plain(_ label: String) -> DetailMetadataItem { DetailMetadataItem(label: label) }

    private static func yearText(_ date: String) -> String? { date.count >= 4 ? String(date.prefix(4)) : nil }

    private static func year(_ date: String?) -> DetailMetadataItem? { date.flatMap(yearText).map(plain) }

    private static func minutes(_ value: Int?) -> DetailMetadataItem? { value.map { plain("\($0) min") } }

    private static func countLabel(_ value: Int, _ noun: String) -> String { "\(value) \(noun)\(value == 1 ? "" : "s")" }

    private static func count(_ value: Int?, _ noun: String) -> DetailMetadataItem? { value.map { plain(countLabel($0, noun)) } }

    private static func rating(_ value: Double?) -> DetailMetadataItem? {
        value.map { DetailMetadataItem(label: String(format: "★ %.1f", $0), tone: .warning) }
    }

    private static func factItem(_ label: String, _ value: String?) -> DetailFactItem? {
        value.flatMap { $0.isEmpty ? nil : DetailFactItem(label: label, value: $0) }
    }
}
