import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// The live composition's data, bound to the session (report slice 8):
/// library sync over the session's authorized request seam, scoped to the
/// signed-in account's server, account and access grant.
///
/// - Ready binds it: syncs of another scope stop, the cache admits only this
///   scope's partition, and the library list is read with the selected movie
///   library synced (a series library's archive syncs only on Retry, as on Android).
///   Browse waits only for the list (`librariesListed`); the library syncs behind it.
/// - A trip through a not-ready state keeps everything; the next ready of the
///   same scope reads the list and the selected library again (Android
///   refreshes after `AuthorityRestored`).
/// - A refusal of content access, or an outage the last grant no longer
///   covers (`cachedContent` false), withdraws what was read: nothing is
///   served until the same scope is ready again (Android's
///   `ContentAccessAuthority` permits nothing then). The payloads stay cached.
/// - Sign-out, an expired login, Reset connection, another account or another
///   server purge the previous account's cached payloads. A signed-out or
///   expired state purges its server's payloads even when this process never
///   saw that account ready (the cache outlives the process).
/// - Payloads are kept on disk in the bounded `LibraryCacheStore` under Caches:
///   after a relaunch the ready account reads its cached library back, shown
///   as stale when the server cannot answer, and syncs only what changed.
/// - JSON families go through the same seam (`send`) and are decoded by
///   ferrex-client-core; each answer is checked against the bound scope's
///   grant (`LibraryScope.grant`) and dropped when the scope changed meanwhile.
///
/// Nothing happens before the first ready state, so building it is inert.
@MainActor
final class LiveClientData: ClientDataSession {
    let repository: LibraryRepository
    /// The session's seam for the JSON reads client-core decodes (Home, the
    /// library index, watch state).
    let send: ClientRequestSend
    private(set) weak var writeOwner: NativeAuthorityOwner?
    /// Keep only the last confirmed identity for a tap on an already
    /// visible page during an outage. The owner still checks the live
    /// permit before storing it. Only a ready session can send it.
    private(set) var writeIdentity: NativeSessionIdentity?
    /// Waits the given seconds before a `preparing` index read is asked
    /// again; cancellation ends it. Tests replace it.
    var pause: @Sendable (UInt64) async throws -> Void = { seconds in
        try await Task.sleep(for: .seconds(min(seconds, 60)))
    }
    /// A new request id for the library index (canonical lowercase). Tests replace it.
    var makeRequestID: @MainActor () -> String = { UUID().uuidString.lowercased() }
    private(set) var scope: LibraryScope?
    /// Home also follows changes of ready interval that keep the same library grant.
    var homeSessionDidChange: (@MainActor () -> Void)?
    /// A refusal keeps the scope for recovery while it withdraws access.
    /// Check the repository binding as well before timing or continuing a read.
    var readBinding: LibraryRepository.Binding? {
        guard let binding = repository.binding, binding.scope == scope else { return nil }
        return binding
    }
    /// New requests require a verified session. A temporarily retained
    /// library cache is never authority to send a request.
    private(set) var featureSession: FeatureSession?
    weak var downloads: DeviceDownloads?
    private(set) var verifiedIdentity: NativeSessionIdentity?
    private(set) lazy var features = LiveFeatureData(self)
    private var generation: UInt64 = 0
    private var startup: Task<Void, Never>?
    /// Ends once the startup refresh has published the library list, or stopped.
    private var listing: Task<Void, Never>?
    /// The bound scope went through a not-ready state since it was bound.
    private var interrupted = false
    /// The bound scope's content access was withdrawn; what to read again
    /// when it is ready again.
    private var withdrawn: Selection?

    private struct Selection {
        var library: String?
        var seriesCached: Bool
    }

    init(transport: any LibrarySyncTransport, send: @escaping ClientRequestSend = { _ in throw NativeRequestError.notReady },
         store: LibraryCacheStore = LibraryCacheStore()) {
        repository = LibraryRepository(transport: transport, store: store)
        self.send = send
    }

    /// The live data over `session`'s request seam, cached on disk.
    static func over(_ session: SessionModel, collectionWriter: (any CollectionWriter)? = nil) -> LiveClientData {
        let send: ClientRequestSend = { [weak session] request in
            guard let session else { throw NativeRequestError.notReady }
            return try await session.send(request)
        }
        let live = LiveClientData(transport: NativeLibrarySyncTransport(send: send), send: send,
                                  store: LibraryCacheStore(directory: LibraryCacheStore.defaultDirectory))
        live.writeOwner = session.writeOwner
        live.downloads = session.downloads
        live.features.collectionWriter = collectionWriter
        return live
    }

    /// Build the sources once. Artwork is composed beside them.
    func makeClientData() -> ClientData {
        ClientData(catalog: LiveLibraryCatalog(data: self), home: LiveHomeFeed(data: self),
                   search: LiveSearch(data: self), features: features,
                   detailRecords: LiveDetailRecords(data: self), detailWatch: LiveDetailWatch(data: self),
                   account: features, session: self)
    }

    // MARK: Session

    func follow(_ state: NativeSessionState) {
        defer { homeSessionDidChange?() }
        defer { features.follow() }
        if let identity = state.identity {
            let next = LibraryScope(identity)
            if featureSession?.scope != next || featureSession?.fullAccess != (identity.scope == .full)
                || verifiedIdentity?.deviceSessionID != identity.deviceSessionID
                || verifiedIdentity?.deviceID != identity.deviceID || verifiedIdentity?.loginGeneration != identity.loginGeneration {
                generation &+= 1
                featureSession = FeatureSession(scope: next, generation: generation, fullAccess: (identity.scope == .full))
            }
        } else {
            featureSession = nil
        }
        verifiedIdentity = state.identity
        switch state {
        case .ready(let identity):
            writeIdentity = identity
            bind(LibraryScope(identity))
            downloads?.connected(self)
        case .signedOut(let server, _), .expired(let server):
            signOut(purging: server)
        case .noServer:
            signOut(purging: nil)
        case .failed(let failure) where failure.withdrawsContent:
            withdraw()
        case .idle, .connecting, .authenticating, .failed:
            if scope != nil { interrupted = true }
        }
    }

    func clearCaches(server: ServerKey, account: AccountKey?) {
        repository.purge(server: server, account: account)
        withdrawn?.seriesCached = false
        // A bound scope that was cleared starts over, signed in as it is.
        if let scope, withdrawn == nil, repository.bound == nil {
            repository.bind(scope)
            start(scope)
        }
    }

    /// Waits for the refresh the binding started: the library list and the
    /// selected movie library's sync.
    func librariesReady() async {
        let startup = self.startup
        await startup?.value
    }

    /// Waits only until that refresh has published the library list (or stopped).
    func librariesListed() async {
        let listing = self.listing
        await listing?.value
    }

    private func bind(_ next: LibraryScope) {
        if next == scope {
            if let withdrawn {
                // Access is back under the same grant: read what was shown again.
                self.withdrawn = nil
                interrupted = false
                repository.bind(next)
                refresh(next, selected: withdrawn.library, syncSeries: withdrawn.seriesCached)
            } else if interrupted {
                interrupted = false
                restore(next)
            }
            return
        }
        interrupted = false
        withdrawn = nil
        if let previous = scope, previous.partition.server != next.partition.server
            || previous.partition.account != next.partition.account {
            repository.purge(server: previous.partition.server, account: previous.partition.account)
        }
        scope = next
        repository.bind(next)
        start(next)
    }

    private func start(_ scope: LibraryScope) {
        refresh(scope, selected: nil, syncSeries: false)
    }

    /// The list and the selected library again after the session was not
    /// ready. A series library is synced again only when its cache already
    /// holds bundles (an incremental sync); its first full sync stays on Retry.
    private func restore(_ scope: LibraryScope) {
        refresh(scope, selected: repository.state.selectedLibraryId, syncSeries: repository.state.seriesAccessor != nil)
    }

    /// Starts the refresh `librariesReady` and `librariesListed` wait for.
    private func refresh(_ scope: LibraryScope, selected: String?, syncSeries: Bool) {
        startup?.cancel()
        let repository = self.repository
        let (listed, signal) = AsyncStream<Void>.makeStream()
        listing = Task {
            for await _ in listed { break }
        }
        startup = Task {
            defer { signal.finish() }
            _ = await repository.refreshLibraries(scope, selectedLibraryId: selected, syncSeriesSelected: syncSeries,
                                                  listed: { signal.yield() })
        }
    }

    /// Nothing read under the bound scope is served until it is ready again;
    /// its payloads stay cached for then.
    private func withdraw() {
        writeIdentity = nil
        guard scope != nil, withdrawn == nil else { return }
        withdrawn = Selection(library: repository.state.selectedLibraryId,
                              seriesCached: repository.state.seriesAccessor != nil)
        interrupted = false
        startup?.cancel()
        startup = nil
        listing = nil
        repository.unbind()
    }

    /// Nothing stays bound; the bound account's payloads are purged, and with
    /// `server`, every account's on that server.
    private func signOut(purging server: ServerKey?) {
        writeIdentity = nil
        startup?.cancel()
        startup = nil
        listing = nil
        interrupted = false
        withdrawn = nil
        if let previous = scope {
            scope = nil
            repository.purge(server: previous.partition.server, account: previous.partition.account)
        }
        if let server { repository.purge(server: server, account: nil) }
    }
}

extension NativeSessionFailure {
    /// The server refused content access, or the outage outlived the last
    /// grant: nothing read under it may stay on screen.
    var withdrawsContent: Bool {
        switch self {
        case .accessRejected: true
        case .unavailable(_, _, let cachedContent, _): !cachedContent
        default: false
        }
    }
}
