import Foundation
import FerrexFoundation
import FerrexPresentationCore
import FerrexConnectFfi

/// The phone navigation controller owns candidate frames, retry, playback
/// exclusion and admission. Only answer a read from this ready interval.
/// A cache miss, failed page or unavailable route is never a deletion.
extension LiveFeatureData {
    func read(_ request: ShellRestoreRequest) async -> ShellRestoreRead? {
        do {
            guard let session, let identity = data?.verifiedIdentity,
                  case .ready(let scope) = ShellSessionPhase(.ready(identity)),
                  scope == request.scope, session.scope.grant.accountID == scope.authority.account.lowercased(),
                  scope.identity == (request.envelope?.identity ?? scope.identity),
                  request.items.count <= 64, request.collections.count <= 64 else { return nil }
            let data = try current(session)
            var candidates: [ContentId] = []
            for key in request.items where eligible(key, in: session) {
                candidates.append(try ContentId(key))
            }
            let routes = try await data.resolve(candidates, in: session)
            let missing = request.items.filter { key in
                guard eligible(key, in: session), let id = try? ContentId(key),
                      let route = routes[id], route.detailRoute != nil else { return true }
                return !route.matches(key)
            }
            // A complete directory proves both presence and absence for all
            // stored collection keys. Never rely on a stale item count.
            var absent: [CollectionKey] = []
            if !request.collections.isEmpty {
                let headers = try await directory(in: session)
                let visible = Set(headers.map(\.id))
                absent = request.collections.filter { !visible.contains($0.lowercased()) }
            }
            var admitted: ShellEnvelope?
            if let envelope = request.envelope {
                let needsList = envelope.movieLibraryId != nil || envelope.seriesLibraryId != nil
                    || !envelope.libraries.isEmpty || envelope.viewports.contains { $0.key.hasPrefix("library:") }
                    || envelope.layoutVisits.contains { $0.key.hasPrefix("library:") }
                let libraries = needsList ? try await data.restoreLibraries(in: session) : [:]
                admitted = Self.admit(envelope, libraries: libraries)
            }
            _ = try current(session)
            return ShellRestoreRead(missingItems: missing, missingCollections: absent, envelope: admitted)
        } catch {
            return nil
        }
    }

    private func eligible(_ key: ItemKey, in session: FeatureSession) -> Bool {
        guard key.shellKeysAreValid, key.media != "00000000-0000-0000-0000-000000000000" else { return false }
        return key.library.map { session.scope.permits($0.lowercased()) } ?? true
    }

    /// Keep the selected query and layout only for a concrete library of
    /// the expected kind. Never rebuild a content route from a UI hint.
    static func admit(_ envelope: ShellEnvelope, libraries: [String: ShellTab]) -> ShellEnvelope {
        func checked(_ key: String?, _ tab: ShellTab) -> String? {
            guard let id = key?.lowercased(), libraries[id] == tab else { return nil }
            return id
        }
        func allowedViewport(_ key: String) -> Bool {
            guard key.hasPrefix("library:") else {
                return key == "home" || key.hasPrefix("home:") || key.hasPrefix("home-row:") || key.hasPrefix("search:")
            }
            let parts = key.split(separator: ":", maxSplits: 3, omittingEmptySubsequences: false)
            guard parts.count == 4 else { return false }
            switch parts[1] {
            case "Movies": return checked(String(parts[2]), .movies) != nil
            case "Series": return checked(String(parts[2]), .series) != nil
            default: return false
            }
        }
        var draft = ShellEnvelopeDraft(envelope)
        draft.movieLibraryId = checked(envelope.movieLibraryId, .movies)
        draft.seriesLibraryId = checked(envelope.seriesLibraryId, .series)
        draft.libraries = envelope.libraries.filter { checked($0.libraryId, $0.tab) != nil }
        draft.viewports = envelope.viewports.compactMap { anchor in
            guard allowedViewport(anchor.key) else { return nil }
            // Opaque item keys may refer to deleted or withdrawn media.
            // Re-anchor by ordinal on freshly loaded, permitted results.
            return ShellViewport(key: anchor.key, itemId: nil, index: anchor.index, offset: anchor.offset)
        }
        draft.layoutVisits = envelope.layoutVisits.filter { allowedViewport($0.key) }
        // Phone routes are carried by the typed stack. Never import arbitrary
        // route strings from a previous process.
        return draft.envelope(identity: envelope.identity, frameRoutes: [])
    }
}

extension LiveClientData {
    /// Require a current answer when stored library state needs verification.
    /// The startup catalog can legitimately serve a stale or empty cache.
    func restoreLibraries(in session: FeatureSession) async throws -> [String: ShellTab] {
        try requireCurrent(session)
        let libraries = try await repository.currentLibraries(session.scope)
        try requireCurrent(session)
        var allowed: [String: ShellTab] = [:]
        for library in libraries {
            switch library.kind {
            case .movies: allowed[library.id] = .movies
            case .series: allowed[library.id] = .series
            case .unknown: break
            }
        }
        return allowed
    }
}
