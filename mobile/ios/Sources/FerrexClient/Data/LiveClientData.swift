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
///   server purge the previous account's cached payloads.
///
/// Nothing happens before the first ready state, so building it is inert.
@MainActor
final class LiveClientData: ClientDataSession {
    let repository: LibraryRepository
    private(set) var scope: LibraryScope?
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

    init(transport: any LibrarySyncTransport, store: LibraryCacheStore = LibraryCacheStore()) {
        repository = LibraryRepository(transport: transport, store: store)
    }

    /// The live data over `session`'s request seam.
    static func over(_ session: SessionModel) -> LiveClientData {
        LiveClientData(transport: NativeLibrarySyncTransport(send: { [weak session] request in
            guard let session else { throw NativeRequestError.notReady }
            return try await session.send(request)
        }))
    }

    /// The sources this data supplies; build them once. Home, Search, artwork
    /// and watch state stay open seams (later lanes), so detail pages stay
    /// unavailable until a watch source exists.
    func makeClientData() -> ClientData {
        ClientData(catalog: LiveLibraryCatalog(data: self), detailRecords: LiveDetailRecords(data: self), session: self)
    }

    // MARK: Session

    func follow(_ state: NativeSessionState) {
        switch state {
        case .ready(let identity):
            bind(LibraryScope(identity))
        case .noServer, .signedOut, .expired:
            signOut()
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
        guard scope != nil, withdrawn == nil else { return }
        withdrawn = Selection(library: repository.state.selectedLibraryId,
                              seriesCached: repository.state.seriesAccessor != nil)
        interrupted = false
        startup?.cancel()
        startup = nil
        listing = nil
        repository.unbind()
    }

    private func signOut() {
        startup?.cancel()
        startup = nil
        listing = nil
        interrupted = false
        withdrawn = nil
        guard let previous = scope else { return }
        scope = nil
        repository.purge(server: previous.partition.server, account: previous.partition.account)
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
