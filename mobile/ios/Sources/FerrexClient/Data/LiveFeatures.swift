import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// A ready interval is shorter than the cache's lifetime. Reconnects and
/// withdrawals invalidate outstanding reads even if the next grant is equal.
struct FeatureSession: Equatable, Sendable {
    let scope: LibraryScope
    let generation: UInt64
    let fullAccess: Bool

    var grant: FeatureGrant {
        FeatureGrant(accountId: scope.grant.accountID, serverId: scope.grant.serverID,
                     policyRevision: scope.grant.policyRevision, corpusRevision: scope.grant.corpusRevision,
                     permittedLibraries: scope.permitted.sorted())
    }
}

extension FeatureRequest {
    /// The session owner still validates the path, sets credentials and
    /// applies its hard byte cap. Admin refusals are not content evidence.
    func native(content: Bool) throws -> NativeRequest {
        guard path.hasPrefix("/api/v1/") else { throw NativeRequestError.invalidPath }
        let verb: NativeRequest.Method = switch method {
        case .get: .get
        case .post: .post
        case .put: .put
        case .patch: .patch
        case .delete: .delete
        }
        return NativeRequest(verb, path: String(path.dropFirst()),
                             query: query.map { NativeRequest.QueryItem($0.name, $0.value) },
                             body: body.map(NativeRequest.Body.json),
                             evidence: content ? [.reachability, .accessRefusal] : [.reachability],
                             maximumResponseBytes: Int(maximumBytes))
    }
}

extension LiveClientData {
    func requireCurrent(_ session: FeatureSession) throws {
        try Task.checkCancellation()
        guard session == featureSession, repository.bound == session.scope else {
            throw NativeRequestError.stale
        }
    }

    /// Check both sides of each suspension. Large JSON answers are decoded
    /// off the main actor. Never retry a write because decoding failed.
    func feature<Value: Sendable>(_ request: FeatureRequest, in session: FeatureSession,
                                  content: Bool = true,
                                  decode: @escaping @Sendable (ClientCoreAnswer) throws -> Value) async throws -> Value {
        try requireCurrent(session)
        let answer = ClientCoreAnswer(try await send(request.native(content: content)))
        try requireCurrent(session)
        let value = try await Task.detached(priority: .userInitiated) { try decode(answer) }.value
        try requireCurrent(session)
        return value
    }

    /// Resolve unique typed IDs in first-seen order. An unsuccessful batch
    /// throws, so no caller can confuse a partial result with a deletion.
    func resolve(_ items: [ContentId], in session: FeatureSession) async throws -> [ContentId: ContentRoute] {
        try requireCurrent(session)
        var seen = Set<ContentId>()
        let unique = items.filter { seen.insert($0).inserted }
        var result: [ContentId: ContentRoute] = [:]
        for start in stride(from: 0, to: unique.count, by: 50) {
            let batch = try ReferenceRequestHandle(grant: session.grant, requestId: makeRequestID(),
                                                   items: Array(unique[start...].prefix(50)))
            let resolved = try await feature(batch.request(), in: session) { answer in
                try batch.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            for row in resolved { result[row.item] = row.route }
        }
        return result
    }
}

extension ContentId {
    init(_ item: ItemKey) throws {
        guard item.shellKeysAreValid else { throw FeatureRequestError.Invalid }
        let kind: ContentKind = switch item.kind {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
        self.init(kind: kind, mediaId: item.media.lowercased())
    }
}

extension ContentRoute {
    var detailRoute: BrowseDetailRoute? {
        let kind: BrowseMediaKind = switch item.kind {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
        guard let media = BrowseID(item.mediaId), let library = BrowseID(libraryId) else { return nil }
        return BrowseDetailRoute(kind: kind, media: media, series: seriesId.flatMap { BrowseID($0) }, library: library)
    }

    /// Missing hints may be filled in. An existing hint that now points
    /// somewhere else must never silently redirect a stored detail.
    func matches(_ key: ItemKey) -> Bool {
        (try? ContentId(key)) == item
            && (key.library == nil || key.library?.lowercased() == libraryId)
            && (key.series == nil || key.series?.lowercased() == seriesId)
    }
}

extension HomeMediaKind {
    func contentId(_ media: String) -> ContentId {
        let kind: ContentKind = switch self {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
        return ContentId(kind: kind, mediaId: media)
    }
}
