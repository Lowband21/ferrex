import Foundation
import FlatBuffers
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
import FerrexConnectFfi

/// Detail records from library sync (DET-01 to DET-06), as Android's
/// `DetailCache.resolve` reads them.
///
/// - Cached movies come from library sync. An unplaced or uncached movie
///   uses one current reference without waiting for a library archive.
/// - A series, season or episode comes from its library's series bundles
///   when that archive was synced (Retry on a series library); otherwise its
///   series' one bundle is fetched on its own (Android's occurrence
///   hydration) and kept apart from the sync cache.
/// - A missing library or parent is filled only by a current, authorized
///   reference. A conflicting hint is never silently redirected.
@MainActor
final class LiveDetailRecords: DetailRecordSource {
    private weak var data: LiveClientData?

    init(data: LiveClientData) {
        self.data = data
    }

    func record(for item: ItemKey) async -> DetailRecordLoad {
        guard let data, let scope = data.scope else { return .failed(message: "Sign in to load details.") }
        guard let media = LibraryIdentity.canonical(item.media) else {
            return .loaded(Self.missing("This title's identity is not valid."), freshness: .fresh)
        }
        guard item.shellKeysAreValid,
              item.library.map({ scope.permits($0.lowercased()) }) ?? true else {
            return .loaded(Self.missing("This title is outside the libraries this account may browse."), freshness: .fresh)
        }
        if item.kind == .movie {
            return await movie(item, media: media, scope: scope, data: data)
        }
        var target = item
        if item.library == nil || ((item.kind == .season || item.kind == .episode) && item.series == nil) {
            guard let session = data.featureSession, session.scope == scope else {
                return .failed(message: "Sign in to resolve this title.")
            }
            do {
                let key = try ContentId(item)
                let results = try await data.resolve([key], in: session)
                guard let resolved = results[key], resolved.matches(item), let route = resolved.detailRoute else {
                    return .loaded(Self.missing("This title is no longer available."), freshness: .fresh)
                }
                target = route.item
            } catch {
                return .failed(message: "This title could not be checked. Retry.")
            }
        }
        guard let library = target.library.flatMap(LibraryIdentity.canonical), scope.permits(library) else {
            return .loaded(Self.missing("This title is outside the libraries this account may browse."), freshness: .fresh)
        }
        let series = item.kind == .series ? media : target.series.flatMap(LibraryIdentity.canonical)
        return await seriesItem(item.kind, media, series: series, library: library, scope: scope, data: data)
    }

    /// A failure says nothing about the session: the page only leaves the line out.
    func playsFrom(_ item: ItemKey) async -> PlaysFrom? {
        guard let data, let session = data.featureSession, let media = LibraryIdentity.canonical(item.media) else { return nil }
        let request = NativeRequest(path: "api/v1/media/\(media)/from", evidence: [], maximumResponseBytes: 16 << 10)
        guard let answer = try? await data.send(request), answer.isSuccess, data.featureSession == session else { return nil }
        return try? answer.decodeEnvelope(PlaysFrom.self)
    }

    private func movie(_ item: ItemKey, media: String, scope: LibraryScope, data: LiveClientData) async -> DetailRecordLoad {
        let session = data.featureSession
        if let library = item.library.flatMap(LibraryIdentity.canonical),
           let accessor = await data.repository.movies(scope, library: library), let movie = accessor.movieById(media) {
            guard data.scope == scope, data.repository.bound == scope, data.featureSession == session,
                  movie.libraryId.canonical == library else { return .failed(message: "The session changed. Retry.") }
            return .loaded(.movie(DetailMapping.movie(movie)), freshness: freshness(of: library, data: data))
        }
        guard let session, session.scope == scope else { return .failed(message: "Sign in to resolve this title.") }
        do {
            guard let movie = try await data.resolvedMovie(item, in: session) else {
                return .loaded(Self.missing("This movie is no longer available."), freshness: .fresh)
            }
            return .loaded(.movie(movie), freshness: .fresh)
        } catch {
            return .failed(message: "This movie could not be checked. Retry.")
        }
    }

    private func seriesItem(_ kind: ItemKind, _ media: String, series: String?, library: String, scope: LibraryScope,
                            data: LiveClientData) async -> DetailRecordLoad {
        let repository = data.repository
        let session = data.featureSession
        let current = { @MainActor in
            !Task.isCancelled && data.scope == scope && repository.bound == scope && data.featureSession == session
        }
        let cached = await repository.series(scope, library: library)
        guard current() else { return .failed(message: "The session changed. Retry.") }
        if let cached, let record = DetailMapping.record(kind, media, in: cached) {
            guard DetailMapping.library(of: record) == library,
                  DetailMapping.seriesID(of: record) == series else {
                return .failed(message: "The series no longer matches this title. Retry.")
            }
            return .loaded(record, freshness: freshness(of: library, data: data))
        }
        guard let series else { return .loaded(Self.missing(Self.notCached(kind)), freshness: .fresh) }
        guard session?.scope == scope else { return .failed(message: "Sign in to resolve this series.") }
        let result = await repository.hydratedSeries(scope, library: library, seriesId: series, current: current)
        guard current() else { return .failed(message: "The session changed. Retry.") }
        switch result {
        case nil:
            return .failed(message: "The session changed. Retry.")
        case .some(.failure(let failure)):
            return .failed(message: failure.message)
        case .some(.success(let accessor)):
            guard let record = DetailMapping.record(kind, media, in: accessor) else {
                return .loaded(Self.missing(Self.notCached(kind)), freshness: .fresh)
            }
            guard DetailMapping.library(of: record) == library,
                  DetailMapping.seriesID(of: record) == series else {
                return .failed(message: "Series bundle owner did not match")
            }
            return .loaded(record, freshness: .fresh)
        }
    }

    /// The selected library's freshness as a detail page shows it.
    private func freshness(of library: String, data: LiveClientData) -> DetailFreshness {
        let state = data.repository.state
        guard state.selectedLibraryId == library else { return .fresh }
        switch state.freshness {
        case .syncing: return .syncing
        case .staleOffline(let message, _): return .staleOffline(message: message)
        case .errorRetryable(let message, _), .corruptRebuilding(let message, _): return .failed(message: message)
        case .seriesCacheIncomplete(let progress): return progress.syncInProgress ? .syncing : .fresh
        case .empty, .fresh: return .fresh
        }
    }

    private static func missing(_ message: String) -> DetailRecord {
        .missing(title: "Details unavailable", message: message)
    }

    private static func notCached(_ kind: ItemKind) -> String {
        switch kind {
        case .season: "Season not found in cached series bundles. Retry episodes or recover the connection."
        case .episode: "Episode not found in cached series bundles. Retry episodes or recover the connection."
        default: "Series not found in the selected repository cache. Retry cache sync or recover the connection."
        }
    }
}

/// Generated FlatBuffers references to detail records (Android `DetailModels`
/// `toDetail`): blank text is absent, zero counts and ratings are unknown.
/// Required titles are decoded from their bytes (`LibraryWire.text`), never
/// through the generated force-unwrapped accessor.
enum DetailMapping {
    static func seriesID(of record: DetailRecord) -> String? {
        switch record {
        case .series(let series, _, _): series.id
        case .season(_, let series, _): series?.id
        case .episode(let episode, _, _): episode.series
        case .movie, .missing: nil
        }
    }

    static func record(_ kind: ItemKind, _ media: String, in accessor: SeriesLibraryAccessor) -> DetailRecord? {
        switch kind {
        case .movie:
            return nil
        case .series:
            guard let series = accessor.seriesById(media) else { return nil }
            let bundle = accessor.bundle(for: media)
            let seasons = (bundle?.seasons ?? []).map(season).sorted {
                (seasonOrder(number: $0.number), $0.number) < (seasonOrder(number: $1.number), $1.number)
            }
            let episodes = ordered((bundle?.episodes ?? []).map(episode))
            return .series(self.series(series), seasons: seasons,
                           episodes: episodes.isEmpty
                               ? .unavailable(message: "Episodes unavailable for this series bundle. Retry episodes to refresh the current per-series cache root.")
                               : .available(episodes))
        case .season:
            guard let season = accessor.seasonById(media) else { return nil }
            let seriesId = season.seriesId.canonical
            let episodes = accessor.bundle(for: seriesId)?.episodes(inSeason: Int(season.seasonNumber)) ?? []
            return .season(self.season(season), series: accessor.seriesById(seriesId).map(series),
                           episodes: ordered(episodes.map(episode)))
        case .episode:
            guard let value = accessor.episodeById(media) else { return nil }
            let seriesId = value.seriesId.canonical
            let bundle = accessor.bundle(for: seriesId)
            let siblings = bundle?.episodes(inSeason: Int(value.seasonNumber)) ?? []
            var selected = episode(value)
            if value.seasonNumber > 1, value.episodeNumber > 0, let current = selected.file {
                selected.hasEarlierSeasonForStory = bundle?.episodes.contains { previous in
                    guard previous.seasonNumber > 0, previous.seasonNumber < value.seasonNumber,
                          previous.episodeNumber > 0, previous.seriesId.canonical == seriesId,
                          previous.id.canonical != value.id.canonical,
                          let file = previous.file.flatMap({ DetailMapping.file($0) })
                    else { return false }
                    return file.id != current.id
                } == true
            }
            return .episode(selected, series: accessor.seriesById(seriesId).map(series),
                            siblings: ordered(siblings.map(episode)))
        }
    }

    /// The library a record belongs to.
    static func library(of record: DetailRecord) -> String? {
        switch record {
        case .movie(let movie): movie.library
        case .series(let series, _, _): series.library
        case .season(_, let series, _): series?.library
        case .episode(let episode, _, _): episode.library
        case .missing: nil
        }
    }

    static func movie(_ value: ferrex_media_MovieReference) -> DetailMovie {
        let details = value.details
        return DetailMovie(
            id: value.id.canonical, library: value.libraryId.canonical,
            title: LibraryWire.text(value.titleSegmentArray) ?? "",
            tagline: clean(details?.tagline), overview: clean(details?.overview), releaseDate: clean(details?.releaseDate),
            runtimeMinutes: positive(details?.runtime), contentRating: clean(details?.contentRating),
            voteAverage: rating(details?.voteAverage), genres: details.map { genres($0.genres) } ?? [],
            status: clean(details?.status), tmdbID: tmdb(value.tmdbId), fileName: value.file?.filename,
            file: value.file.flatMap { DetailMapping.file($0) }, poster: image(details?.primaryPosterIid, .poster),
            backdrop: image(details?.primaryBackdropIid, .backdrop), cast: details.map { cast($0.cast) } ?? [],
            crew: details.map { crew($0.crew) } ?? [], recommendations: details.map { related($0.recommendations) } ?? [],
            similar: details.map { related($0.similar) } ?? [])
    }

    static func series(_ value: ferrex_media_SeriesReference) -> DetailSeries {
        let details = value.details
        return DetailSeries(
            id: value.id.canonical, library: value.libraryId.canonical,
            title: LibraryWire.text(value.titleSegmentArray) ?? "",
            tagline: clean(details?.tagline), overview: clean(details?.overview),
            firstAirDate: clean(details?.firstAirDate), lastAirDate: clean(details?.lastAirDate),
            seasonCount: positive(details?.availableSeasons) ?? positive(details?.numberOfSeasons),
            episodeCount: positive(details?.availableEpisodes) ?? positive(details?.numberOfEpisodes),
            contentRating: clean(details?.contentRating), voteAverage: rating(details?.voteAverage),
            genres: details.map { genres($0.genres) } ?? [], status: clean(details?.status),
            inProduction: details?.inProduction ?? false, tmdbID: tmdb(value.tmdbId),
            poster: image(details?.primaryPosterIid, .poster), backdrop: image(details?.primaryBackdropIid, .backdrop),
            cast: details.map { cast($0.cast) } ?? [], crew: details.map { crew($0.crew) } ?? [],
            recommendations: details.map { related($0.recommendations) } ?? [],
            similar: details.map { related($0.similar) } ?? [])
    }

    static func season(_ value: ferrex_media_SeasonReference) -> DetailSeason {
        let details = value.details
        let number = UInt32(value.seasonNumber)
        return DetailSeason(
            id: value.id.canonical, number: number, title: clean(details?.name) ?? "Season \(number)",
            overview: clean(details?.overview), airDate: clean(details?.airDate),
            episodeCount: positive(details?.episodeCount), runtimeMinutes: positive(details?.runtime),
            poster: image(details?.primaryPosterIid, .poster))
    }

    static func episode(_ value: ferrex_media_EpisodeReference) -> DetailEpisode {
        let details = value.details
        let season = UInt32(value.seasonNumber)
        let number = UInt32(value.episodeNumber)
        return DetailEpisode(
            id: value.id.canonical, library: value.libraryId.canonical, series: value.seriesId.canonical,
            season: value.seasonId.canonical, seasonNumber: season, episodeNumber: number,
            title: clean(details?.name) ?? "S\(season) E\(number)", overview: clean(details?.overview),
            airDate: clean(details?.airDate), runtimeMinutes: positive(details?.runtime), fileName: value.file?.filename,
            file: value.file.flatMap { DetailMapping.file($0) }, still: image(details?.primaryStillIid, .still),
            guestStars: details.map { cast($0.guestStars) } ?? [], crew: details.map { crew($0.crew) } ?? [])
    }

    /// A reference's media file and the scan's facts about it (Android's
    /// `MediaFile` with its `media_file_metadata`); blank codec names are
    /// absent, a zero duration unknown.
    static func file(_ value: ferrex_files_MediaFile) -> DetailPlaybackFile? {
        guard let id = value.id?.canonical, UUID(uuidString: id) != nil else { return nil }
        let metadata = value.metadata
        let duration = metadata?.duration ?? 0
        return DetailPlaybackFile(id: id, fileName: LibraryWire.text(value.filenameSegmentArray),
                                  videoCodec: clean(metadata?.videoCodec), audioCodec: clean(metadata?.audioCodec),
                                  colorTransfer: clean(metadata?.colorTransfer),
                                  durationSeconds: duration.isFinite && duration > 0 ? duration : nil)
    }

    private static func ordered(_ episodes: [DetailEpisode]) -> [DetailEpisode] {
        episodes.enumerated().sorted {
            ($0.element.seasonNumber, $0.element.episodeNumber, $0.offset)
                < ($1.element.seasonNumber, $1.element.episodeNumber, $1.offset)
        }.map { $0.element }
    }

    private static func cast(_ credits: FlatbufferVectorOfCast) -> [DetailCredit] {
        credits.map { credit in
            DetailCredit(id: identity(person: credit.profile?.personId, credit: credit.creditId, tmdb: credit.id,
                                      name: credit.name),
                         name: clean(credit.name) ?? "Unknown cast member", role: clean(credit.character),
                         department: clean(credit.knownForDepartment), profile: image(credit.profile?.profileIid, .profile),
                         personID: Int64(exactly: credit.id).flatMap { $0 > 0 ? $0 : nil })
        }
    }

    private static func crew(_ credits: FlatbufferVectorOfCrew) -> [DetailCredit] {
        credits.map { credit in
            DetailCredit(id: identity(person: credit.profile?.personId, credit: credit.creditId, tmdb: credit.id,
                                      name: credit.name),
                         name: clean(credit.name) ?? "Unknown crew member", role: clean(credit.job) ?? "Crew",
                         department: clean(credit.department) ?? "Crew", profile: image(credit.profile?.profileIid, .profile),
                         personID: Int64(exactly: credit.id).flatMap { $0 > 0 ? $0 : nil })
        }
    }

    private static func related(_ refs: FlatbufferVectorOfRelated) -> [DetailRelatedTitle] {
        refs.map { DetailRelatedTitle(tmdbID: tmdb($0.tmdbId), title: clean($0.title)) }
    }

    private static func genres(_ genres: FlatbufferVectorOfGenres) -> [String] {
        genres.compactMap { clean($0.name) }
    }

    /// Person id, else credit id, else TMDB id, else name (stable within its list).
    private static func identity(person: ferrex_ids_Uuid?, credit: String?, tmdb: UInt64, name: String?) -> String {
        if let person { return person.canonical }
        if let credit = clean(credit) { return credit }
        if tmdb > 0 { return "tmdb:\(tmdb)" }
        return clean(name) ?? ""
    }

    private static func image(_ iid: ferrex_ids_Uuid?, _ role: DetailImageRef.Role) -> DetailImageRef? {
        iid.map { DetailImageRef(key: $0.canonical, role: role) }
    }

    private static func clean(_ text: String?) -> String? {
        guard let trimmed = text?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }

    private static func positive<Value: BinaryInteger>(_ value: Value?) -> Int? {
        guard let value, value > 0 else { return nil }
        return Int(exactly: value)
    }

    private static func rating(_ value: Float32?) -> Double? {
        guard let value, value > 0, value.isFinite else { return nil }
        return Double(value)
    }

    private static func tmdb(_ value: UInt64) -> Int64? {
        value > 0 ? Int64(exactly: value) : nil
    }
}

typealias FlatbufferVectorOfCast = FlatbufferVector<ferrex_details_CastCredit>
typealias FlatbufferVectorOfCrew = FlatbufferVector<ferrex_details_CrewCredit>
typealias FlatbufferVectorOfRelated = FlatbufferVector<ferrex_details_RelatedMediaRef>
typealias FlatbufferVectorOfGenres = FlatbufferVector<ferrex_details_GenreInfo>
