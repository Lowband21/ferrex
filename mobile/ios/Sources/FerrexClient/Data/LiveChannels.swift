import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// One negotiated directory visit. Visits are invalid across reconnects
/// even if the server later restores an identical grant.
struct ChannelDirectory: Sendable {
    let session: FeatureSession
    let client: ChannelClientHandle
    let cards: [ChannelCard]
    let mode: ChannelModeView?
}

struct ChannelRow: Sendable, Identifiable {
    let id: String
    let title: String?
    let route: BrowseDetailRoute?
    let resumeMS: UInt64?
}

struct ChannelSelection: Sendable {
    let detail: ChannelDetail
    let rows: [ChannelRow]
    let forecast: ChannelForecast?
    let playback: ChannelSessionView?
    let validUntil: ContinuousClock.Instant?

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

    func channels(in session: FeatureSession) async throws -> ChannelDirectory {
        let data = try current(session)
        let client = try await channelClient(in: session)
        let cards = try await data.feature(client.directory(), in: session) { a in
            try client.cards(status: a.status, retryAfter: a.retryAfter, body: a.body)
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
        return ChannelDirectory(session: session, client: client, cards: cards, mode: mode)
    }

    private func channelRows(_ programme: [ChannelProgramme], in session: FeatureSession) async throws -> [ChannelRow] {
        let data = try current(session)
        let routes = try await data.resolve(programme.map(\.item), in: session)
        return programme.map { item in
            let route = routes[item.item]?.detailRoute
            return ChannelRow(id: item.key, title: route == nil ? nil : item.title, route: route,
                              resumeMS: route == nil ? nil : item.resumeMs)
        }
    }

    /// Read the definition again before using a directory card. No channel
    /// selection, ticket request or watch write is involved.
    func channel(_ card: ChannelCard, from directory: ChannelDirectory) async throws -> ChannelSelection? {
        let session = directory.session
        let data = try current(session)
        guard session.fullAccess, directory.cards.contains(card), !card.unavailable else { return nil }
        let client = directory.client
        let detail: ChannelDetail
        do {
            detail = try await data.feature(client.definition(channel: card.id), in: session) { a in
                try client.decodeDefinition(channel: card.id, status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
        } catch ResponseError.NotFound {
            return nil
        }
        guard !detail.card.unavailable, !detail.card.archived else { return nil }
        guard detail.card.base == card.base else { throw ChannelDeliveryError.changed }
        let forecast: ChannelForecast?
        let start = ContinuousClock.now
        if detail.card.kind == .personal {
            let limit = client.support().maxForecast
            forecast = try await data.feature(client.forecast(channel: card.id, limit: limit), in: session) { a in
                try client.decodeForecast(revision: card.revision, limit: limit, status: a.status,
                                          retryAfter: a.retryAfter, body: a.body)
            }
        } else {
            forecast = nil
        }
        let rows = try await channelRows(forecast?.programme ?? detail.programme, in: session)
        let playback = directory.mode?.sessions.first {
            $0.channelId == card.id && $0.kind == card.kind && $0.definitionRevision == card.revision &&
                $0.item.map { item in rows.contains { row in
                    guard let key = row.route?.item else { return false }
                    return (try? ContentId(key)) == item
                } } == true
        }
        let deadline = forecast.map { start.advanced(by: .milliseconds(min($0.refreshAfterMs, 86_400_000))) }
        let result = ChannelSelection(detail: detail, rows: rows, forecast: forecast, playback: playback, validUntil: deadline)
        if forecast?.stale == false, !result.isFresh(at: .now) { throw ChannelDeliveryError.changed }
        return result
    }

    func followsSeries(_ tmdb: UInt64, in session: FeatureSession) async throws -> Bool {
        let client = try await channelClient(in: session)
        let members = try await current(session).feature(client.following(), in: session, content: false) { a in
            try client.decodeFollowing(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        return members.contains(where: { $0.series == tmdb })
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

    func previewChannel(title: String, collection: CollectionHeader, from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil) async throws -> ChannelConfirmation {
        let client = directory.client
        guard collection.owned, replacing.map({ directory.cards.contains($0) }) ?? true else { throw ChannelDeliveryError.refused }
        let draft = try client.collection(title: title, collection: collection.id, limit: client.support().maxEntries,
                                          base: replacing?.base)
        return try await channelPreview(draft, in: directory.session)
    }

    func previewChannel(title: String, items: [ItemKey], from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil) async throws -> ChannelConfirmation {
        let session = directory.session
        guard session.fullAccess, (1...50).contains(items.count), replacing.map({ directory.cards.contains($0) }) ?? true else {
            throw ChannelDeliveryError.refused
        }
        let client = directory.client
        let routes = try await current(session).resolve(items.map { try ContentId($0) }, in: session)
        let ordered = try items.map { key -> ContentRoute in
            guard let route = routes[try ContentId(key)], route.matches(key) else { throw ChannelDeliveryError.changed }
            return route
        }
        return try await channelPreview(client.manual(title: title, items: ordered, limit: client.support().maxEntries,
                                                      base: replacing?.base), in: session)
    }

    func previewChannel(title: String, schedule: ChannelSchedule, from directory: ChannelDirectory,
                        replacing: ChannelCard? = nil) async throws -> ChannelConfirmation {
        guard replacing.map({ directory.cards.contains($0) }) ?? true else { throw ChannelDeliveryError.refused }
        let draft = try directory.client.personal(title: title, schedule: schedule, base: replacing?.base)
        return try await channelPreview(draft, in: directory.session)
    }

    /// One explicit send. This feature has no persistence or automatic
    /// retries. On uncertain delivery, reread before the next user action.
    private func submitChannel(_ change: ChannelMutationHandle, in session: FeatureSession) async throws -> ChannelChange {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let request = try change.request(grant: session.grant)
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
        guard directory.cards.contains(card) else { throw ChannelDeliveryError.changed }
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
