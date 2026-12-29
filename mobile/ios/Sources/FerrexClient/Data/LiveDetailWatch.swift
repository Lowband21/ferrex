import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// A detail page's watch state (WATCH-01, WATCH-02), read through
/// ferrex-client-core's watch decoders as Android's `refreshDetailProgress`
/// reads a page's facts:
///
/// - A movie or an episode: its own progress (`GET api/v1/media/{id}/progress`,
///   `decodeMediaProgress` for the logical id), read whatever else answers.
/// - A series, a season or an episode reads the series by its TMDB id or,
///   for an approved local series, by its library copy UUID. Its
///   watch status (`GET api/v1/watch/series/{tmdbOrLibrarySeriesID}`, `SeriesWatchHandle`),
///   decoded and read window by window off the main actor. Its per-episode
///   states and next episode are keyed by season and episode number; they are
///   matched to the page's own episodes by those numbers, never through the
///   next episode's playable file id. The progress of the page's episodes the
///   status reports in progress, and of a next episode that resumes, is read
///   too, so Play resumes where the server says.
/// - Without a series identity, or if a status cannot be read, an
///   episode page reads its own progress only, as Android's episode page,
///   which never reads the status. A season page then reads every one of its
///   episodes' progress. Android's season resume differs: it reads the
///   season's episodes on every season page, alongside the status, and stops
///   at the first one that resumes; this page reads them only without the
///   status, and all of them, so a ready snapshot claims nothing it did not
///   read. A series page has nothing else to read, so a status that cannot
///   be read makes it unavailable.
/// - Progress is read `progressChunk` items at a time (Android's season resume
///   reads four at a time), in episode order, bounded by the page's own
///   episodes; after a chunk with a failure nothing more is read. A ready
///   snapshot has read every item these reads choose. An episode page
///   without the status knows only its own progress.
/// - A failed read makes the snapshot unavailable with its reason; what was
///   read stays in it. An answer that arrives after the scope changed is dropped.
///
/// Movie and episode actions use the owner's journal and the global watch
/// revision captured on this page. Resume still uses ordinary progress.
/// Without a verified owner this stays a read-only source.
@MainActor
final class LiveDetailWatch: DetailWatchSource {
    static let progressChunk = 4

    private weak var data: LiveClientData?

    init(data: LiveClientData) {
        self.data = data
    }

    static func progressPath(_ media: MediaKey) -> String { MediaProgressRead.path(media) }
    static func seriesPath(_ tmdb: UInt64) -> String { "api/v1/watch/series/\(tmdb)" }

    func snapshot(for record: DetailRecord) async -> DetailWatchSnapshot {
        guard let data, let identity = data.writeIdentity else {
            return Self.unavailable("Sign in to read watch state.")
        }
        guard let interval = Self.reviewInterval(data) else { return Self.stale }
        do {
            return try await read(record, data, interval, identity)
        } catch {
            return Self.unavailable("The watch read stopped. Retry.")
        }
    }

    func perform(_ command: WatchCommand, on target: DetailWatchTarget, for record: DetailRecord) async -> DetailWatchSnapshot {
        guard case .reviewed(let reviewed) = target else { return await snapshot(for: record) }
        guard reviewed.target.media == WatchReadPlan(record).media,
              let data, Self.reviewInterval(data) == reviewed.interval, let owner = data.writeOwner,
              let identity = data.writeIdentity, LibraryScope(identity) == data.scope else { return Self.stale }
        let change: NativeWatchChange
        switch command {
        case .markWatched: change = .markWatched
        case .markUnwatched: change = .markUnwatched
        case .clearProgress: change = .clearProgress
        case .retryWrite: change = .retry
        case .reload, .undo: return await snapshot(for: record)
        }
        var notice: String?
        var waiting = false
        do {
            switch try await owner.enqueueWatch(change, on: reviewed.target, for: identity) {
            case .committed: break
            case .pending: waiting = true
            case .conflict: notice = "Watch history changed. Review the latest state before trying again."
            case .rejected: notice = "The server declined this change. Check watch history before trying again."
            }
        } catch NativeRequestError.stale {
            // The rejected tap still belongs to the retired page. A reload
            // here would hand that page a target for the new account.
            return Self.stale
        } catch {
            notice = "Couldn’t confirm this change. Reload watch history before trying again."
        }
        guard Self.current(data, reviewed.interval, identity) else { return Self.stale }
        var result = await snapshot(for: record)
        if waiting, result.reviewed == nil { result.writeNotice = Self.pendingNotice }
        if let notice { result.writeNotice = notice }
        return result
    }

    private static let pendingNotice = "Saved on this device. Watch history will update when the server confirms."

    private static func unavailable(_ message: String) -> DetailWatchSnapshot {
        DetailWatchSnapshot(availability: .unavailable(message: message), manual: false, clear: false, bulk: false)
    }

    private static var stale: DetailWatchSnapshot {
        unavailable(ClientCoreReadFailure.transport(.stale).message)
    }

    private static func reviewInterval(_ data: LiveClientData) -> UUID? {
        guard !Task.isCancelled, data.readBinding != nil, !data.repository.state.libraryAccessRefused else { return nil }
        return data.repository.reviewInterval
    }

    /// A new login can have exactly the same catalog and content grant.
    /// Renewal of the existing login can change the grant timestamps.
    private static func current(_ data: LiveClientData, _ interval: UUID, _ identity: NativeSessionIdentity) -> Bool {
        guard reviewInterval(data) == interval, let live = data.writeIdentity else { return false }
        return live.deviceID == identity.deviceID && live.deviceSessionID == identity.deviceSessionID
            && live.scope == identity.scope && live.loginGeneration == identity.loginGeneration
    }

    private func read(_ record: DetailRecord, _ data: LiveClientData, _ interval: UUID,
                      _ identity: NativeSessionIdentity) async throws -> DetailWatchSnapshot {
        let plan = WatchReadPlan(record)
        var snapshot = DetailWatchSnapshot(availability: .ready, manual: false, clear: false, bulk: false)
        var keys = plan.own
        var failure: ClientCoreReadFailure?
        if plan.tmdb != nil || plan.localSeries != nil {
            let status = try await readSeries(plan.tmdb ?? 0, localSeries: plan.localSeries, episodes: plan.episodes, data)
            guard Self.current(data, interval, identity) else { return Self.stale }
            switch status {
            case .success(let read):
                snapshot.series = read.watch
                if let next = read.watch.nextUp, next.resumes { keys.append(next.episode) }
                keys += read.inProgress
            case .failure(let refused):
                if plan.needsStatus { failure = refused } else { keys += plan.withoutStatus }
            }
        } else {
            keys += plan.withoutStatus
        }
        var unique: [MediaKey] = []
        for key in keys where !unique.contains(key) { unique.append(key) }
        var start = 0
        while failure == nil, start < unique.count {
            let chunk = Array(unique[start..<min(start + Self.progressChunk, unique.count)])
            start += chunk.count
            let answers = try await readProgress(chunk, data)
            guard Self.current(data, interval, identity) else { return Self.stale }
            for (key, answer) in zip(chunk, answers) {
                switch answer {
                case .failure(let refused): if failure == nil { failure = refused }
                case .success(let progress?): snapshot.progress[key] = progress
                case .success(nil): break
                }
            }
        }
        if let failure {
            snapshot.availability = .unavailable(message: failure.message)
        } else if let media = plan.media, let key = plan.own.first,
                  let owner = data.writeOwner, owner.session.state.identity != nil {
            let saved = snapshot.progress[key].map {
                NativeSavedProgress(position: $0.positionSeconds, duration: $0.durationSeconds, completed: $0.completed)
            }
            do {
                let target = try await owner.watchTarget(media, progress: saved, for: identity)
                snapshot.reviewed = DetailWatchReview(target: target, interval: interval)
                snapshot.pending = target.pending && !target.deferred
                snapshot.failedWrite = target.deferred
                snapshot.manual = target.isWatched != nil && !target.deferred
                snapshot.clear = target.hasProgress && !target.deferred
                if target.pending && target.needsReview {
                    snapshot.writeNotice = "The previous change is saved. Its original title still needs verification."
                } else if target.pending {
                    snapshot.writeNotice = Self.pendingNotice
                } else if target.needsReview {
                    snapshot.writeNotice = "The last change did not apply. Review the latest watch history."
                } else if owner.session.writeIssue == .storageUnavailable {
                    snapshot.writeNotice = "Some playback progress couldn’t be saved on this device."
                } else if target.playbackPending {
                    snapshot.writeNotice = "Playback progress is waiting for server confirmation."
                } else if target.playbackNeedsReview {
                    snapshot.writeNotice = "The server declined a playback update. Check the resume position before playing."
                }
            } catch NativeRequestError.stale {
                return Self.stale
            } catch {
                snapshot.writeNotice = "Watch changes are unavailable. Reload to try again."
            }
            guard Self.current(data, interval, identity) else { return Self.stale }
        }
        return snapshot
    }

    /// One chunk's progress, read at once; the answers in the chunk's order.
    private func readProgress(_ chunk: [MediaKey], _ data: LiveClientData) async throws
        -> [Result<DetailProgress?, ClientCoreReadFailure>] {
        try await withThrowingTaskGroup(of: (Int, Result<DetailProgress?, ClientCoreReadFailure>).self) { group in
            for (index, key) in chunk.enumerated() {
                group.addTask {
                    let answer = try await self.readProgress(key, data)
                    return (index, answer)
                }
            }
            var answers = [Result<DetailProgress?, ClientCoreReadFailure>](repeating: .success(nil), count: chunk.count)
            for try await (index, answer) in group { answers[index] = answer }
            return answers
        }
    }

    /// One item's progress; nil when it has neither progress nor a completion.
    private func readProgress(_ key: MediaKey, _ data: LiveClientData) async throws
        -> Result<DetailProgress?, ClientCoreReadFailure> {
        try await MediaProgressRead.read(key, send: data.send)
    }

    /// The series' watch status for the page's `episodes`; the decode runs off
    /// the main actor and only what the page uses comes back.
    private func readSeries(_ tmdb: UInt64, localSeries: UUID?, episodes: [DetailEpisode], _ data: LiveClientData) async throws
        -> Result<SeriesStatusRead, ClientCoreReadFailure> {
        var keys: [EpisodeNumber: MediaKey] = [:]
        for episode in episodes {
            guard let key = DetailKey.canonical(episode.id) else { continue }
            let number = EpisodeNumber(season: episode.seasonNumber, episode: episode.episodeNumber)
            if keys[number] == nil { keys[number] = key }
        }
        let path = localSeries.map { "api/v1/watch/series/" + $0.uuidString.lowercased() } ?? Self.seriesPath(tmdb)
        let request = NativeRequest(.get, path: path, accept: .json, evidence: [.reachability, .accessRefusal])
        switch try await ClientCoreReads.exchange(data.send, request) {
        case .failure(let failure):
            return .failure(failure)
        case .success(let answer):
            let numbered = keys
            return await Task.detached(priority: .userInitiated) {
                SeriesStatusReading.read(answer, tmdb: tmdb, localSeries: localSeries, keys: numbered)
            }.value
        }
    }
}

/// What a page reads besides the series' status.
private struct WatchReadPlan {
    /// The page's own item (a movie or an episode), read whatever the status answers.
    var own: [MediaKey] = []
    var media: NativeWatchMedia?
    /// The series' TMDB id, when the page reads its status.
    var tmdb: UInt64?
    var localSeries: UUID?
    /// The page's episodes, which the status is matched to.
    var episodes: [DetailEpisode] = []
    /// A status that cannot be read leaves nothing to read (a series page).
    var needsStatus = false
    /// Read instead of the status's choice when there is no status (a season page's episodes).
    var withoutStatus: [MediaKey] = []

    init(_ record: DetailRecord) {
        func copyID(_ owner: DetailSeries?) -> UUID? {
            owner.flatMap { UUID(uuidString: $0.id) }
        }
        func tmdbID(_ owner: DetailSeries?) -> UInt64? {
            guard let tmdb = owner?.tmdbID, tmdb > 0 else { return nil }
            return UInt64(tmdb)
        }
        switch record {
        case .movie(let movie):
            own = DetailKey.canonical(movie.id).map { [$0] } ?? []
            media = UUID(uuidString: movie.id).map { NativeWatchMedia(logical: $0, kind: .movie) }
        case .episode(let episode, let owner, let siblings):
            own = DetailKey.canonical(episode.id).map { [$0] } ?? []
            media = UUID(uuidString: episode.id).map { NativeWatchMedia(logical: $0, kind: .episode) }
            tmdb = tmdbID(owner)
            if tmdb == nil { localSeries = copyID(owner) }
            episodes = siblings + [episode]
        case .season(_, let owner, let list):
            tmdb = tmdbID(owner)
            if tmdb == nil { localSeries = copyID(owner) }
            episodes = list
            withoutStatus = list.sorted { ($0.seasonNumber, $0.episodeNumber) < ($1.seasonNumber, $1.episodeNumber) }
                .compactMap { DetailKey.canonical($0.id) }
        case .series(let owner, _, let list):
            tmdb = tmdbID(owner)
            if tmdb == nil { localSeries = copyID(owner) }
            if case .available(let available) = list { episodes = available }
            needsStatus = true
        case .missing:
            break
        }
    }
}

/// An episode's place in its series, as the watch status keys it.
private struct EpisodeNumber: Hashable {
    let season: UInt32
    let episode: UInt32
}

/// The status as the page uses it.
private struct SeriesStatusRead {
    var watch: DetailSeriesWatch
    /// The page's episodes the status reports in progress, in the status's episode order.
    var inProgress: [MediaKey] = []
}

/// The series watch status's decode, off the main actor: the handle stays
/// here and only the page's counts, states and keys leave.
private enum SeriesStatusReading {
    static func read(_ answer: ClientCoreAnswer, tmdb: UInt64, localSeries: UUID?, keys: [EpisodeNumber: MediaKey])
        -> Result<SeriesStatusRead, ClientCoreReadFailure> {
        let handle: SeriesWatchHandle
        switch ClientCoreReads.decoding({
            if let localSeries {
                return try SeriesWatchHandle.decodeLocal(series: localSeries.uuidString, status: answer.status,
                                                         retryAfter: answer.retryAfter, body: answer.body)
            }
            return try SeriesWatchHandle.decode(requestedTmdbSeriesId: tmdb, status: answer.status,
                                         retryAfter: answer.retryAfter, body: answer.body)
        }) {
        case .failure(let failure): return .failure(failure)
        case .success(let decoded): handle = decoded
        }
        let summary = handle.summary()
        var watch = DetailSeriesWatch(counts: DetailWatchCounts(
            watched: summary.watched, total: summary.totalEpisodes, inProgress: summary.inProgress,
            completed: summary.totalEpisodes > 0 && summary.watched >= summary.totalEpisodes))
        var inProgress: [MediaKey] = []
        var offset: UInt32 = 0
        while offset < summary.seasonCount {
            let window = handle.seasons(offset: offset, limit: .max)
            guard !window.seasons.isEmpty else { break }
            for season in window.seasons {
                watch.seasons[UInt32(season.seasonNumber)] = DetailWatchCounts(
                    watched: season.watched, total: season.total, inProgress: season.inProgress,
                    completed: season.isCompleted)
            }
            offset += UInt32(window.seasons.count)
        }
        offset = 0
        while offset < summary.episodeCount {
            let window = handle.episodes(offset: offset, limit: .max)
            guard !window.episodes.isEmpty else { break }
            for episode in window.episodes {
                let number = EpisodeNumber(season: UInt32(episode.seasonNumber), episode: UInt32(episode.episodeNumber))
                guard let key = keys[number] else { continue }
                watch.episodes[key] = episode.state.watch
                if episode.state == .inProgress { inProgress.append(key) }
            }
            offset += UInt32(window.episodes.count)
        }
        if let hint = summary.nextEpisode {
            let number = EpisodeNumber(season: UInt32(hint.seasonNumber), episode: UInt32(hint.episodeNumber))
            if let key = keys[number] {
                watch.nextUp = DetailNextUp(episode: key, seasonNumber: number.season, episodeNumber: number.episode,
                                            resumes: hint.reason == .resumeInProgress)
            }
        }
        return .success(SeriesStatusRead(watch: watch, inProgress: inProgress))
    }
}

extension SeriesEpisodeState {
    var watch: EpisodeWatch {
        switch self {
        case .unwatched: .unwatched
        case .inProgress: .inProgress
        case .completed: .completed
        }
    }
}
