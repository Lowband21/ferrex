import Foundation
import Observation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// Only parsed targets cross from native intake. Resolution never accepts
/// credentials, changes the active account, opens a frame or starts playback.
enum ClientContentTarget: Hashable, Sendable {
    case media(ItemKey)
    case collection(BrowseID)
}

/// Non-navigable rows carry no previously visible metadata.
struct CollectionMemberRow: Sendable, Identifiable {
    let id: String
    let title: String?
    let subtitle: String?
    let route: BrowseDetailRoute?
    var catalog: CatalogTarget? = nil
}

/// The live features share the session owner. The observable generation lets
/// the host discard private, in-memory views on a withdrawal or grant change.
@MainActor
@Observable
final class LiveFeatureData: ShellRestoreReader {
    @ObservationIgnored weak var data: LiveClientData?
    @ObservationIgnored weak var collectionWriter: (any CollectionWriter)?
    var saveTarget: CollectionSaveTarget?
    var connectionTrails = ShellFrameMemory<MediaConnections.Trail>()
    var detailChoices = ShellFrameMemory<DetailChoice>()
    private(set) var builder: CollectionBuilderModel
    @ObservationIgnored weak var channelHome: HomeFeedModel?
    var channelGuide = ChannelGuideMemory()
    private(set) var collectionRevision: UInt64 = 0
    private(set) var session: FeatureSession?
    var canSaveCollections: Bool { session?.fullAccess == true && collectionWriter != nil }

    init(_ data: LiveClientData) {
        self.data = data
        builder = CollectionBuilderModel(service: LiveCollectionBuilder(data: data))
        session = data.featureSession
    }

    func follow() {
        let next = data?.featureSession
        if next != session {
            saveTarget = nil
            connectionTrails = ShellFrameMemory()
            detailChoices = ShellFrameMemory()
            builder.cancel()
            if let data { builder = CollectionBuilderModel(service: LiveCollectionBuilder(data: data)) }
            channelGuide = ChannelGuideMemory()
            session = next
        }
    }

    func current(_ session: FeatureSession) throws -> LiveClientData {
        guard let data, session == self.session else { throw NativeRequestError.stale }
        try data.requireCurrent(session)
        return data
    }

    func didSaveCollection() { collectionRevision &+= 1 }

    func verified(_ identity: NativeSessionIdentity) throws -> FeatureSession {
        guard let session, let live = data?.verifiedIdentity, session.scope == LibraryScope(identity),
              live.deviceID == identity.deviceID, live.deviceSessionID == identity.deviceSessionID,
              live.loginGeneration == identity.loginGeneration, session.fullAccess == (identity.scope == .full) else {
            throw NativeRequestError.stale
        }
        _ = try current(session)
        return session
    }

    /// Fetch every directory page. Empty intermediate pages can be the
    /// result of server-side filtering. Never expose a partial list.
    func directory(in session: FeatureSession) async throws -> [CollectionHeader] {
        let data = try current(session)
        let read = try CollectionDirectoryHandle(grant: session.grant)
        var rows: [CollectionHeader] = []
        while true {
            let page = try await data.feature(read.request(), in: session) { answer in
                try read.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            rows.append(contentsOf: page.collections)
            if !page.more { return rows }
        }
    }

    /// A bare 404 can mean a server without this route. Confirm absence
    /// against a complete directory before pruning a stored member frame.
    func collection(_ id: BrowseID, in session: FeatureSession) async throws -> CollectionHeader? {
        let data = try current(session)
        do {
            return try await data.feature(collectionDetail(collection: id.value), in: session) { answer in
                try decodeCollectionDetail(grant: session.grant, collection: id.value,
                                           status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
        } catch ResponseError.NotFound {
            let directory = try await directory(in: session)
            return directory.first { $0.id == id.value }
        } catch ResponseError.Forbidden {
            try data.requireCurrent(session)
            return nil
        }
    }

    /// Resolve normal members in bounded batches before releasing any title.
    /// Normal membership is deliberately separate from the authoring base.
    func members(of header: CollectionHeader, in session: FeatureSession) async throws -> [CollectionMemberRow] {
        let data = try current(session)
        let read = try CollectionItemsHandle(collection: header.id, revision: header.revision)
        var members: [CollectionMemberRow] = []
        while true {
            let page = try await data.feature(read.request(), in: session) { answer in
                try read.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            let routes = try await data.resolve(page.items.compactMap {
                $0.title == nil || $0.catalog != nil ? nil : $0.item
            }, in: session)
            for row in page.items {
                if let target = row.catalog {
                    let allowed = session.scope.permits(target.library) && (header.libraryId == nil || header.libraryId == target.library)
                    members.append(CollectionMemberRow(id: row.key, title: allowed ? row.title : nil,
                                                       subtitle: allowed ? row.subtitle : nil, route: nil,
                                                       catalog: allowed ? target : nil))
                    continue
                }
                let route = routes[row.item]?.detailRoute
                let visible = route != nil && (header.libraryId == nil || header.libraryId == route?.library.value)
                members.append(CollectionMemberRow(id: row.key, title: visible ? row.title : nil,
                                                   subtitle: visible ? row.subtitle : nil, route: visible ? route : nil))
            }
            if !page.more { return members }
        }
    }

    func resolveContent(_ target: ClientContentTarget, for identity: NativeSessionIdentity) async throws -> Surface? {
        let session = try verified(identity)
        let data = try current(session)
        let surface: Surface?
        do {
            switch target {
            case .media(let key):
                guard key.shellKeysAreValid, let item = try? ContentId(key) else { return nil }
                if let library = key.library, !session.scope.permits(library.lowercased()) { return nil }
                let resolved = try await data.resolve([item], in: session)
                guard let route = resolved[item], route.matches(key), let detail = route.detailRoute else { return nil }
                surface = .detail(item: detail.item)
            case .collection(let id):
                guard let header = try await collection(id, in: session) else { return nil }
                surface = .collectionMembers(collection: header.id)
            }
        } catch ResponseError.Forbidden {
            try data.requireCurrent(session)
            return nil
        }
        try data.requireCurrent(session)
        return surface
    }
}
