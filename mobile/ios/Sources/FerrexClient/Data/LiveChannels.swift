import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// One negotiated directory visit. Visits are invalid across reconnects
/// even if the server later restores an identical grant.
struct ChannelDirectory: Sendable {
    let visit = UUID()
    let session: FeatureSession
    let client: ChannelClientHandle
    let cards: [ChannelCard]
    let mode: ChannelModeView?
    var access: [String: SharingAccess] = [:]

    /// Earlier servers returned only channels the viewer owned. A managed
    /// action must still target the same card from this guide visit.
    func canEdit(_ card: ChannelCard) -> Bool {
        cards.contains(card) && access[card.id]?.isOwner != false
    }
}

struct ChannelRow: Sendable, Identifiable, Equatable {
    let id: String
    let title: String?
    let route: BrowseDetailRoute?
    let resumeMS: UInt64?
    let durationMS: UInt64?
    let locked: Bool
    var turn: ChannelTurnPosition? = nil
}

struct ChannelSelection: Sendable {
    let detail: ChannelDetail
    let rows: [ChannelRow]
    let forecast: ChannelForecast?
    let playback: ChannelSessionView?
    let validUntil: ContinuousClock.Instant?
    let programme: ChannelSessionProgramme?
    let committedCount: Int
    var savedSource: ChannelSavedSourceHandle? = nil
    var skip: ChannelGuideSkipHandle? = nil

    var current: ChannelRow? {
        guard let key = programme?.current?.key, let row = rows.first, row.id == key else { return nil }
        return row
    }

    var upcoming: [ChannelRow] {
        Array(rows.prefix(committedCount).dropFirst(current == nil ? 0 : 1))
    }

    var editable: [ChannelRow] {
        guard let programme, programme.session.kind == .finite, programme.session.phase != .exhausted else { return [] }
        let values = programme.canMoveFirst ? Array(rows.prefix(committedCount)) : upcoming
        return values.allSatisfy { $0.route != nil } ? values : []
    }

    func isFresh(at now: ContinuousClock.Instant) -> Bool {
        guard let forecast else { return true }
        return !forecast.stale && (validUntil.map { now < $0 } ?? false)
    }
}

struct ChannelConfirmation: Sendable {
    let definition: ConfirmedChannelHandle
    let session: FeatureSession
    let view: ChannelPreviewView
    let rows: [ChannelRow]
}

enum ChannelDeliveryError: Error {
    case changed
    case uncertain
    case refused
    /// Nobody answered. The server is away, and will be back.
    case away
}

extension ChannelCard {
    var base: ChannelBase { ChannelBase(id: id, revision: revision, kind: kind) }
}

extension LiveFeatureData {
    private func channelClient(in session: FeatureSession) async throws -> ChannelClientHandle {
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let data = try current(session)
        return try await data.feature(channelCapabilities(), in: session, content: false) { a in
            try ChannelClientHandle(grant: session.grant, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func guideClient(in session: FeatureSession) async throws -> ChannelClientHandle {
        let data = try current(session)
        let base = try await channelClient(in: session)
        let client: ChannelClientHandle
        do {
            client = try await data.feature(base.extraCapabilities(), in: session, content: false) { a in
                try base.withExtras(status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
        } catch {
            try data.requireCurrent(session)
            try Task.checkCancellation()
            client = base
        }
        return client
    }

    func channelCards(_ client: ChannelClientHandle, in session: FeatureSession) async throws -> [ChannelCard] {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        return try await data.feature(client.directory(), in: session) { a in
            try client.cards(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func channels(in session: FeatureSession) async throws -> ChannelDirectory {
        let data = try current(session)
        let client = try await guideClient(in: session)
        let (cards, access) = try await data.feature(client.directory(), in: session) { answer in
            let cards = try client.cards(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            return (cards, try SharingAccess.channels(answer.body))
        }
        guard let device = data.verifiedIdentity?.deviceID.uuidString.lowercased() else { throw NativeRequestError.stale }
        let mode: ChannelModeView?
        do {
            mode = try await data.feature(client.mode(), in: session) { a in
                try client.decodeMode(device: device, status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
        } catch ResponseError.NotFound {
            mode = nil
        }
        try data.requireCurrent(session)
        return ChannelDirectory(session: session, client: client, cards: cards, mode: mode, access: access)
    }

    func channelHistory(_ card: ChannelCard, from directory: ChannelDirectory, cursor: String?) async throws -> ChannelHistory {
        let session = directory.session
        let data = try current(session)
        guard session.fullAccess, directory.cards.contains(card), !card.unavailable, !card.archived else {
            throw ChannelDeliveryError.changed
        }
        let client = directory.client
        let page = try await data.feature(client.activity(channel: card.id, cursor: cursor), in: session) { a in
            try client.decodeActivity(channel: card.id, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        let routes = try await data.resolve(page.events.compactMap(\.item), in: session)
        let rows = page.events.map { event -> ChannelEvent in
            guard let key = event.item, routes[key]?.detailRoute != nil else {
                return ChannelEvent(id: event.id, recordedMs: event.recordedMs, skipped: event.skipped, item: nil, title: nil)
            }
            return event
        }
        return ChannelHistory(events: rows, cursor: page.cursor)
    }

    func channelChoices(_ card: ChannelCard, from directory: ChannelDirectory, cursor: String?) async throws -> ChannelEpisodePage {
        let session = directory.session
        let data = try current(session)
        guard session.fullAccess, directory.cards.contains(card), !card.unavailable, !card.archived, card.kind == .personal else {
            throw ChannelDeliveryError.changed
        }
        let client = directory.client
        return try await data.feature(client.savedEpisodes(channel: card.id, cursor: cursor), in: session) { a in
            try client.decodeSavedEpisodes(base: card.base, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func channelRows(_ programme: [ChannelProgramme], in session: FeatureSession) async throws -> [ChannelRow] {
        let data = try current(session)
        let routes = try await data.resolve(programme.map(\.item), in: session)
        return programme.map { item in
            let route = routes[item.item]?.detailRoute
            return ChannelRow(id: item.key, title: route == nil ? nil : item.title, route: route,
                              resumeMS: route == nil ? nil : item.resumeMs, durationMS: route == nil ? nil : item.durationMs,
                              locked: route != nil && item.locked, turn: route == nil ? nil : item.turn)
        }
    }

    /// Enrich the existing guide with one reference lookup per batch of 50.
    /// A missing reference must also hide the title from local search.
    func currentChannelTitles(from directory: ChannelDirectory) async throws -> [String: String] {
        let session = directory.session
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let visible = directory.cards.filter { !$0.unavailable && !$0.archived }
        let rows = (directory.mode?.sessions ?? []).filter { saved in
            directory.access[saved.channelId]?.progress != .shared &&
            (saved.phase == .paused || saved.phase == .playing) && saved.currentTitle != nil &&
            visible.contains { $0.id == saved.channelId && $0.kind == saved.kind }
        }
        let routes = try await data.resolve(rows.compactMap(\.item), in: session)
        var titles = [String: String]()
        for card in visible where directory.access[card.id]?.progress == .shared {
            titles[card.id] = directory.access[card.id]?.bookmark?.title
        }
        var episodes = [String: [(channel: String, series: String)]]()
        for row in rows {
            guard let key = row.item, let route = routes[key]?.detailRoute else { continue }
            titles[row.channelId] = row.currentTitle
            if route.kind == .episode, let series = route.series {
                episodes[route.library.value, default: []].append((row.channelId, series.value))
            }
        }
        // One cached lookup per library. Missing series metadata leaves the
        // episode title searchable. A missing reference admits neither.
        for (library, programmes) in episodes {
            try Task.checkCancellation()
            guard let index = await data.repository.series(session.scope, library: library) else { continue }
            for (channel, series) in programmes {
                guard let episode = titles[channel], let show = index.seriesById(series),
                      show.libraryId.canonical == library, let name = LibraryWire.text(show.titleSegmentArray),
                      !name.isEmpty, !episode.localizedCaseInsensitiveContains(name) else { continue }
                titles[channel] = "\(name) · \(episode)"
            }
        }
        try data.requireCurrent(session)
        return titles
    }

    /// Read the definition again before using a directory card. No channel
    /// selection, ticket request or watch write is involved.
    func channel(_ card: ChannelCard, from directory: ChannelDirectory) async throws -> ChannelSelection? {
        let session = directory.session
        let data = try current(session)
        guard session.fullAccess, directory.cards.contains(card), !card.unavailable else { return nil }
        let client = directory.client
        let target: ChannelEditTarget
        do {
            target = try await data.feature(client.definition(channel: card.id), in: session) { a in
                try client.decodeForEdit(channel: card.id, status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
        } catch ResponseError.NotFound {
            return nil
        }
        let detail = target.detail
        guard !detail.card.unavailable, !detail.card.archived else { return nil }
        guard detail.card.base == card.base else { throw ChannelDeliveryError.changed }
        // A definition is the saved recipe. Its original expansion may no
        // longer match the session being resumed, including after an edit.
        // A shared programme is chosen at admission. Keep the saved definition
        // for editing and artwork without reading the viewer's separate run.
        let shared = directory.access[card.id]?.progress == .shared
        let saved = shared ? nil : directory.mode?.sessions.first { $0.channelId == card.id && $0.kind == card.kind }
        var programme: ChannelSessionProgramme?
        var skip: ChannelGuideSkipHandle?
        if let saved {
            let current = try await data.feature(client.session(channel: card.id), in: session) { a in
                try client.decodeGuideSession(channel: card.id, status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
            guard current.programme.session == saved else { throw ChannelDeliveryError.changed }
            programme = current.programme
            skip = current.skip
        }
        let start = ContinuousClock.now
        var forecast: ChannelForecast?
        if !shared && card.kind == .personal {
            let limit = client.support().maxForecast
            do {
                forecast = try await data.feature(client.forecast(channel: card.id, limit: limit), in: session) { a in
                    try client.decodeForecast(revision: card.revision, limit: limit, status: a.status,
                                              retryAfter: a.retryAfter, body: a.body)
                }
            } catch {
                try data.requireCurrent(session)
                // A forecast is optional while a confirmed turn is available.
                if programme == nil { throw error }
            }
        }
        let committed: [ChannelProgramme]
        if let programme {
            committed = [programme.current].compactMap { $0 } + programme.remaining
        } else {
            committed = detail.programme
        }
        let deadline = forecast.map { start.advanced(by: .milliseconds(min($0.refreshAfterMs, 86_400_000))) }
        let fresh = forecast?.stale == false && (deadline.map { .now < $0 } ?? false)
        let rows = try await channelRows(committed + (fresh ? (forecast?.programme ?? []) : []), in: session)
        let playback: ChannelSessionView? = saved.flatMap { saved in
            guard let item = saved.item else { return saved }
            guard let first = rows.first, first.id == programme?.current?.key, let key = first.route?.item,
                  (try? ContentId(key)) == item else { return nil }
            return saved
        }
        return ChannelSelection(detail: detail, rows: rows, forecast: forecast, playback: playback, validUntil: deadline,
                                programme: programme, committedCount: committed.count, savedSource: target.saved, skip: skip)
    }

    func updatedLineup(_ order: [ChannelProgramme], for card: ChannelCard,
                       from directory: ChannelDirectory) async throws -> [ChannelRow] {
        guard directory.session.fullAccess, directory.cards.contains(card),
              !card.unavailable, !card.archived, card.kind == .finite, directory.mode?.active == nil,
              let run = directory.mode?.sessions.first(where: { $0.channelId == card.id && $0.kind == .finite }),
              run.definitionRevision < card.revision, !order.isEmpty else { throw ChannelDeliveryError.changed }
        let rows = try await channelRows(order, in: directory.session)
        _ = try current(directory.session)
        return rows
    }

    func followsSeries(_ tmdb: UInt64, in session: FeatureSession) async throws -> Bool {
        try await followingChannel(for: tmdb, in: session) != nil
    }

    func followingChannel(for tmdb: UInt64, in session: FeatureSession) async throws -> String? {
        let client = try await channelClient(in: session)
        let members = try await current(session).feature(client.following(), in: session, content: false) { a in
            try client.decodeFollowing(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        return members.first(where: { $0.series == tmdb })?.channelId
    }

    private func channelPreview(_ draft: ChannelDraftHandle, in session: FeatureSession) async throws -> ChannelConfirmation {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let confirmed = try await data.feature(draft.request(), in: session) { a in
            try draft.confirm(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        let preview = confirmed.view()
        let rows = try await channelRows(preview.programme, in: session)
        guard rows.allSatisfy({ $0.route != nil }) else { throw ChannelDeliveryError.changed }
        return ChannelConfirmation(definition: confirmed, session: session, view: preview, rows: rows)
    }

    func previewChannel(title: String, saved: ChannelSavedSourceHandle, from directory: ChannelDirectory,
                        replacing card: ChannelCard) async throws -> ChannelConfirmation {
        let data = try current(directory.session)
        guard directory.session.fullAccess, !data.repository.state.libraryAccessRefused,
              !card.archived, !card.unavailable, directory.canEdit(card) else { throw ChannelDeliveryError.changed }
        let draft = try saved.preview(grant: directory.session.grant, base: card.base, title: title)
        return try await channelPreview(draft, in: directory.session)
    }

    func previewChannel(title: String, collection: CollectionHeader, from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil, limit: UInt16? = nil) async throws -> ChannelConfirmation {
        let client = directory.client
        guard collection.visibility != nil, replacing.map({ directory.canEdit($0) }) ?? true else { throw ChannelDeliveryError.refused }
        let draft = try client.collection(title: title, collection: collection.id, limit: limit ?? client.support().maxEntries,
                                          base: replacing?.base)
        return try await channelPreview(draft, in: directory.session)
    }

    func previewChannel(title: String, filter: ChannelLineupFilter, from directory: ChannelDirectory,
                        replacing: ChannelCard?, limit: UInt16) async throws -> ChannelConfirmation {
        let data = try current(directory.session)
        guard !data.repository.state.libraryAccessRefused,
              replacing.map({ directory.canEdit($0) }) ?? true else { throw ChannelDeliveryError.refused }
        let draft = try directory.client.filtered(title: title, filter: filter, limit: limit, base: replacing?.base)
        return try await channelPreview(draft, in: directory.session)
    }

    func previewChannel(title: String, items: [ItemKey], from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil, limit: UInt16? = nil) async throws -> ChannelConfirmation {
        let session = directory.session
        guard session.fullAccess, (1...50).contains(items.count), replacing.map({ directory.canEdit($0) }) ?? true else {
            throw ChannelDeliveryError.refused
        }
        let client = directory.client
        let routes = try await current(session).resolve(items.map { try ContentId($0) }, in: session)
        let ordered = try items.map { key -> ContentRoute in
            guard let route = routes[try ContentId(key)], route.matches(key) else { throw ChannelDeliveryError.changed }
            return route
        }
        return try await channelPreview(client.manual(title: title, items: ordered, limit: limit ?? client.support().maxEntries,
                                                      base: replacing?.base), in: session)
    }

    func previewChannel(title: String, schedule: ChannelSchedule, from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil, edits: [ChannelEpisodeEdit] = []) async throws -> ChannelConfirmation {
        guard replacing.map({ directory.canEdit($0) }) ?? true else { throw ChannelDeliveryError.refused }
        let draft: ChannelDraftHandle
        if !edits.isEmpty || (directory.client.extras().episodes && schedule.sources.contains { $0.progress != .ordinary }) {
            draft = try directory.client.chooseEpisodes(title: title, schedule: schedule, base: replacing?.base, edits: edits)
        } else {
            draft = try directory.client.personal(title: title, schedule: schedule, base: replacing?.base)
        }
        return try await channelPreview(draft, in: directory.session)
    }

    /// One explicit send. This feature has no persistence or automatic
    /// retries. On uncertain delivery, reread before the next user action.
    private func submitChannel(_ change: ChannelMutationHandle, in session: FeatureSession) async throws -> ChannelChange {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let request = try change.request(grant: session.grant)
        // An interrupted delivery can still change the shelf on the server.
        defer { if self.session == session { channelHome?.invalidate() } }
        do {
            return try await data.feature(request, in: session, content: false) { a in
                try change.decode(status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
        } catch {
            guard data.featureSession == session else { throw NativeRequestError.stale }
            switch error {
            case ResponseError.Conflict, ResponseError.NotFound: throw ChannelDeliveryError.changed
            case ResponseError.Forbidden, ResponseError.Unauthorized, ResponseError.Rejected: throw ChannelDeliveryError.refused
            default: throw ChannelDeliveryError.uncertain
            }
        }
    }

    func archiveChannel(_ card: ChannelCard, from directory: ChannelDirectory) async throws -> ChannelChange {
        guard directory.canEdit(card) else { throw ChannelDeliveryError.changed }
        let command = try directory.client.archive(base: card.base, archived: !card.archived)
        return try await submitChannel(command, in: directory.session)
    }

    func followSeries(_ series: ItemKey, tmdb: UInt64, in session: FeatureSession) async throws -> ChannelChange {
        let data = try current(session)
        let client = try await channelClient(in: session)
        let key = try ContentId(series)
        guard key.kind == .series, client.support().follow, tmdb > 0 else { throw ChannelDeliveryError.refused }
        let reference = try ReferenceRequestHandle(grant: session.grant, requestId: data.makeRequestID(), items: [key])
        let answer = try await data.feature(reference.request(), in: session) { a in
            try reference.decodeSeries(tmdb: tmdb, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        guard let route = answer, route.matches(series) else {
            throw ChannelDeliveryError.changed
        }
        let command = try client.follow(operation: data.makeRequestID(), item: key, tmdbSeries: tmdb)
        return try await submitChannel(command, in: session)
    }

    func saveChannel(_ preview: ChannelConfirmation, nowMS: Int64) async throws -> ChannelChange {
        let data = try current(preview.session)
        let command = try preview.definition.save(grant: preview.session.grant, operation: data.makeRequestID(), nowMs: nowMS)
        return try await submitChannel(command, in: preview.session)
    }
}

/// Only hydrate a visible row from this session's local catalogue. A
/// missing thumbnail must never start a detail request for every episode.
struct ChannelArtwork {
    let route: BrowseDetailRoute
    let image: BrowseImageKey?
    let subtitle: String?
    var backdrop: BrowseImageKey?
    var still: BrowseImageKey?
}

extension LiveFeatureData {
    /// Read only when the viewer opens the schedule. A repeated series can
    /// have a separate progress policy at each position in the rotation.
    func scheduleNames(_ sources: [ScheduleSource], in visit: ChannelDirectory) async -> [String: String] {
        let session = visit.session
        guard let data = try? current(session) else { return [:] }
        var names = [String: String]()
        let series = sources.filter { $0.kind == .series }.map { ContentId(kind: .series, mediaId: $0.target) }
        if !series.isEmpty, let routes = try? await data.resolve(series, in: session) {
            for (item, resolved) in routes {
                guard !Task.isCancelled, self.session == session else { return [:] }
                guard let route = resolved.detailRoute, let name = await channelArtwork(route)?.subtitle else { continue }
                for source in sources where source.kind == .series && source.target == item.mediaId {
                    names[source.sourceId] = name
                }
            }
        }
        if !Task.isCancelled, visit.client.support().collections, sources.contains(where: { $0.kind == .collection }),
           let headers = try? await directory(in: session) {
            for source in sources where source.kind == .collection {
                names[source.sourceId] = headers.first { $0.id == source.target && $0.visibility != nil }?.title
            }
        }
        guard !Task.isCancelled, (try? current(session)) != nil else { return [:] }
        return names
    }

    func channelArtwork(_ route: BrowseDetailRoute) async -> ChannelArtwork? {
        guard let session, session.fullAccess, let data = try? current(session) else { return nil }
        let library = route.library.value
        let id = route.media.value
        guard session.scope.permitted.contains(library) else { return nil }
        if route.kind == .movie {
            guard let index = await data.repository.movies(session.scope, library: library),
                  let movie = index.movieById(id), movie.libraryId.canonical == library,
                  (try? current(session)) != nil else { return nil }
            let poster = movie.details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) }
            let backdrop = movie.details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) }
            return ChannelArtwork(route: route, image: poster, subtitle: nil, backdrop: backdrop)
        }
        guard route.kind == .episode || route.kind == .series,
              let series = route.kind == .series ? id : route.series?.value,
              let index = await data.repository.series(session.scope, library: library),
              let show = index.seriesById(series), show.libraryId.canonical == library,
              (try? current(session)) != nil else { return nil }
        let title = LibraryWire.text(show.titleSegmentArray)
        let poster = show.details?.primaryPosterIid.map { BrowseImageKey(iid: $0.canonical, category: .poster) }
        let backdrop = show.details?.primaryBackdropIid.map { BrowseImageKey(iid: $0.canonical, category: .backdrop) }
        guard route.kind == .episode, let episode = index.episodeById(id),
              episode.seriesId.canonical == series, episode.libraryId.canonical == library else {
            return ChannelArtwork(route: route, image: poster, subtitle: title, backdrop: backdrop)
        }
        let number = String(format: "S%02u E%02u", UInt32(episode.seasonNumber), UInt32(episode.episodeNumber))
        let still = episode.details?.primaryStillIid.map { BrowseImageKey(iid: $0.canonical, category: .episode) }
        return ChannelArtwork(route: route, image: poster, subtitle: [title, number].compactMap { $0 }.joined(separator: " · "),
                              backdrop: backdrop, still: still)
    }
}
