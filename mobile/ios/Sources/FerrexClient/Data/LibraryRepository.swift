import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// The authority library data is read under: the session's `Authority`
/// (account, server, epoch) and its content-access grant. Two scopes are equal
/// only when both are; a renewal that changes only the grant's timestamps
/// leaves the scope unchanged.
struct LibraryScope: Hashable, Sendable {
    let authority: Authority
    let partition: LibraryPartition
    /// Canonical lowercase library ids the grant permits.
    let permitted: Set<String>
    /// What a JSON answer read under this scope must name.
    let grant: ContentGrant

    init(authority: Authority, serverID: String, policyRevision: Int64, corpusRevision: Int64, permitted ids: [String],
         accountID: String? = nil) {
        let permitted = ids.compactMap(LibraryIdentity.canonical)
        self.authority = authority
        self.permitted = Set(permitted)
        self.grant = ContentGrant(accountID: ClientCoreReads.canonical(accountID ?? authority.account),
                                  serverID: ClientCoreReads.canonical(serverID), policyRevision: policyRevision,
                                  corpusRevision: corpusRevision)
        // Android `ContentAccessAuthority.cacheKey`.
        let key = [serverID, String(policyRevision), String(corpusRevision), permitted.sorted().joined(separator: ",")]
            .joined(separator: ":")
        partition = LibraryPartition(server: authority.server, account: authority.account, grant: key)
    }

    init(_ identity: NativeSessionIdentity) {
        self.init(authority: identity.authority, serverID: identity.access.serverId,
                  policyRevision: identity.access.policyRevision, corpusRevision: identity.access.corpusRevision,
                  permitted: identity.access.permittedLibraryIds, accountID: identity.access.accountId)
    }

    func permits(_ library: String) -> Bool {
        permitted.contains(library)
    }
}

/// The content-access grant's identity (canonical lowercase UUIDs where they
/// are UUIDs): the server, account and revisions every JSON answer read under
/// a scope is checked against, as Android checks them against its binding.
struct ContentGrant: Hashable, Sendable {
    let accountID: String
    let serverID: String
    let policyRevision: Int64
    let corpusRevision: Int64
}

/// How current the selected library's cache is (Android `LibraryFreshness`).
enum LibrarySyncFreshness: Hashable, Sendable {
    case empty
    case syncing
    case fresh(itemCount: Int)
    case staleOffline(message: String, itemCount: Int)
    case seriesCacheIncomplete(SeriesCacheProgress)
    case corruptRebuilding(message: String, quarantined: Int)
    case errorRetryable(message: String, classification: LibraryRetryClassification)
}

/// A series library's bundle progress (Android `LibraryFreshness.SeriesCacheIncomplete`).
struct SeriesCacheProgress: Hashable, Sendable {
    var message: String
    var completedBundles: Int
    var expectedBundles: Int
    var remainingBundleIds: [String]
    var itemCount: Int
    var classification: LibraryRetryClassification
    var failedBundleCount: Int = 0
    var syncInProgress: Bool = false
}

/// What the repository last published (Android `LibraryRepositoryState`).
struct LibraryRepositoryState: Sendable {
    var scope: LibraryScope?
    var libraries: [LibraryInfo] = []
    /// An empty directory is different from a list that has not arrived yet.
    var hasLibraryList = false
    var selectedLibraryId: String?
    var movieAccessor: MovieLibraryAccessor?
    var seriesAccessor: SeriesLibraryAccessor?
    var freshness: LibrarySyncFreshness = .empty

    /// A refused directory admits no actions. A pending first read and a
    /// failed sync of one library do not withdraw the whole catalog.
    var libraryAccessRefused: Bool {
        guard !hasLibraryList, selectedLibraryId == nil,
              case .errorRetryable(_, let reason) = freshness else { return false }
        return reason == .authRequired || reason == .notFound
    }
}

/// Library sync for the bound account (Android `LibraryRepository`).
///
/// - Movie libraries: `movie-batches:sync` with every cached batch version, then
///   one `movie-batches:fetch` per stale batch in batch order; deleted batches
///   are pruned first. The server computes the diff.
/// - Series libraries: `series-bundles:sync`, then `series-bundles:fetch` in
///   chunks of 16 in series order, halving the chunk size while an answer is
///   too large and leaving out a series too large on its own. Progress is
///   kept per chunk, so an interrupted sync resumes with the bundles still
///   missing or stale.
/// - Every answer is published only while its scope is still the bound one,
///   and the cache admits only the bound scope's partition. A job stopped by
///   `bind` or `unbind` (even one that binds the same scope again, as a cache
///   clear does) stores and publishes nothing more.
@MainActor
final class LibraryRepository {
    static let seriesBundleFetchChunkSize = 16
    /// Single series bundles read for detail pages, kept apart from the sync cache.
    static let hydratedBundleLimit = 8

    private(set) var state = LibraryRepositoryState()
    /// Two equal grants can straddle a withdrawal. Old read tasks must
    /// not resume in the later binding. This token never leaves the app.
    struct Binding: Equatable {
        let scope: LibraryScope
        private let interval = UUID()

        fileprivate init(_ scope: LibraryScope) { self.scope = scope }
    }
    private(set) var binding: Binding?
    /// A directory refusal clears the catalog even if the same grant remains
    /// bound for a retry. Earlier reads and user reviews cannot survive it.
    private(set) var reviewInterval = UUID()
    var bound: LibraryScope? { binding?.scope }
    /// A new verified cache view, the library list changing, or an access
    /// change (nil). Progress alone does not cause consumers to rescan a catalog.
    /// A successful complete sync can also establish an item's deletion.
    var catalogDidChange: (@MainActor (LibraryRepositoryState?, _ complete: Bool) -> Void)?
    private let transport: any LibrarySyncTransport
    let store: LibraryCacheStore

    private struct JobKey: Hashable {
        let scope: LibraryScope
        let library: String
        let kind: LibraryPayloadKind

        func isListed(in state: LibraryRepositoryState) -> Bool {
            guard !state.libraryAccessRefused else { return false }
            guard state.hasLibraryList else { return true }
            let expected: LibraryKind = kind == .movieBatches ? .movies : .series
            return state.libraries.contains { $0.id == library && $0.kind == expected }
        }
    }

    private var jobs: [JobKey: (token: UUID, task: Task<LibraryRepositoryState, Never>)] = [:]
    /// Startup and a manual retry may both ask for the directory. Only the
    /// most recent read may cache a list, withdraw access or restore it.
    private var listRequest: UUID?
    /// The tail of admission and purge work on the store. Every read and write
    /// waits for the tail it saw first, so the bound partition is admitted
    /// before anything of it is read or written.
    private var gate: Task<Void, Never>?
    private var hydrated: [(key: String, accessor: SeriesLibraryAccessor)] = []

    init(transport: any LibrarySyncTransport, store: LibraryCacheStore) {
        self.transport = transport
        self.store = store
    }

    // MARK: Binding

    /// Binds to `scope`: syncs in flight stop, nothing published under another
    /// scope stays, and the cache admits only this scope's partition.
    func bind(_ scope: LibraryScope) {
        guard scope != bound else { return }
        listRequest = nil
        binding = Binding(scope)
        reset()
        enqueue { await $0.admit(scope.partition) }
    }

    /// No scope is bound (signed out): nothing stays published or admitted.
    func unbind() {
        guard bound != nil else { return }
        listRequest = nil
        binding = nil
        reset()
        enqueue { await $0.revoke() }
    }

    /// Removes the cached payloads of `server` (one account's, or all). A bound
    /// scope they belong to is unbound first.
    func purge(server: ServerKey, account: AccountKey?) {
        if let bound, bound.authority.server == server, account == nil || bound.authority.account == account {
            unbind()
        }
        enqueue { await $0.purge(server: server, account: account) }
    }

    /// Waits until every admission and purge requested so far has run.
    func settled() async {
        await gate?.value
    }

    private func reset() {
        reviewInterval = UUID()
        for job in jobs.values { job.task.cancel() }
        jobs = [:]
        hydrated = []
        state = LibraryRepositoryState()
        catalogDidChange?(nil, false)
    }

    private func enqueue(_ work: @escaping @Sendable (LibraryCacheStore) async -> Void) {
        let previous = gate
        let store = self.store
        gate = Task {
            await previous?.value
            await work(store)
        }
    }

    // MARK: Sync

    /// Reads the permitted libraries (the cached list when the server cannot
    /// answer) and syncs the selected one unless told not to. A series
    /// library's full archive sync runs only when `syncSeriesSelected`.
    /// `listed` runs once the list is published, before the selected library
    /// syncs (Android publishes the list ahead of its batch loop).
    @discardableResult
    func refreshLibraries(_ scope: LibraryScope, selectedLibraryId: String? = nil, syncSelected: Bool = true,
                          syncSeriesSelected: Bool = true,
                          listed: (@MainActor () -> Void)? = nil) async -> LibraryRepositoryState {
        // A replaced startup task must not consume the new session's
        // first-use marker or start a list read when it finally runs.
        guard bound == scope else { return LibraryRepositoryState() }
        guard !Task.isCancelled else { return state }
        let probe = PlaybackDiagnostics.shared.begin(.libraryReady, classifyUse: true)
        do {
            let result = try await refresh(scope, selectedLibraryId: selectedLibraryId, syncSelected: syncSelected,
                                           syncSeriesSelected: syncSeriesSelected, listed: listed)
            probe?.finish(bound == scope && result.scope == scope ? result.freshness.diagnosticOutcome : .cancelled)
            return result
        } catch {
            probe?.finish(error is CancellationError || bound != scope ? .cancelled : .failed)
            return state
        }
    }

    @discardableResult
    func syncMovieLibrary(_ scope: LibraryScope, _ library: LibraryInfo,
                          knownLibraries: [LibraryInfo]? = nil) async -> LibraryRepositoryState {
        let known = knownLibraries ?? state.libraries
        return await coalesced(JobKey(scope: scope, library: library.id, kind: .movieBatches)) { repository in
            try await repository.syncMovies(scope, library, known)
        }
    }

    @discardableResult
    func syncSeriesLibrary(_ scope: LibraryScope, _ library: LibraryInfo,
                           knownLibraries: [LibraryInfo]? = nil) async -> LibraryRepositoryState {
        let known = knownLibraries ?? state.libraries
        return await coalesced(JobKey(scope: scope, library: library.id, kind: .seriesBundles)) { repository in
            try await repository.syncSeries(scope, library, known)
        }
    }

    private func refresh(_ scope: LibraryScope, selectedLibraryId: String?, syncSelected: Bool,
                         syncSeriesSelected: Bool, listed: (@MainActor () -> Void)?) async throws
        -> LibraryRepositoryState {
        let request = UUID()
        listRequest = request
        await admitted()
        try checkListRequest(request)
        guard scope == bound else { return LibraryRepositoryState() }
        // Only a successful directory read can lift a refusal. In particular,
        // starting a retry and finding an old list on disk cannot lift it.
        if !state.libraryAccessRefused {
            var syncing = state
            syncing.scope = scope
            syncing.freshness = .syncing
            publish(syncing)
        }

        let libraries: [LibraryInfo]
        var probe = PlaybackDiagnostics.shared.begin(.libraryList, classifyUse: true)
        var listResult: PlaybackDiagnostic.Outcome = .failed
        defer { probe?.finish(bound == scope ? listResult : .cancelled) }
        let load: LibraryLoad
        do {
            load = try await loadLibraries(scope, request: request)
            try checkListRequest(request)
        } catch {
            if error is CancellationError { listResult = .cancelled }
            throw error
        }
        if state.libraryAccessRefused {
            guard case .online = load else { return state }
        }
        switch load {
        case .online(let list):
            listResult = .completed
            var next = state
            next.scope = scope
            next.libraries = list
            next.hasLibraryList = true
            publish(next)
            libraries = list
        case .cached(let list, let failure):
            listResult = .cached
            var next = state
            next.scope = scope
            next.libraries = list
            next.hasLibraryList = true
            next.freshness = .staleOffline(message: failure.message, itemCount: 0)
            publish(next)
            libraries = list
        case .corrupt(let message, let quarantined):
            var next = state
            next.scope = scope
            next.freshness = .corruptRebuilding(message: message, quarantined: quarantined)
            return publish(next)
        case .failed(let failure):
            var next = state
            next.scope = scope
            next.freshness = .errorRetryable(message: failure.message, classification: failure.classification)
            return publish(next)
        }
        probe?.finish(bound == scope ? listResult : .cancelled)
        probe = nil
        listed?()

        guard let first = libraries.first else {
            var next = state
            next.scope = scope
            next.libraries = []
            next.selectedLibraryId = nil
            next.movieAccessor = nil
            next.seriesAccessor = nil
            next.freshness = .empty
            return publish(next)
        }
        let selected = libraries.first { $0.id == selectedLibraryId }
            ?? libraries.first { $0.id == state.selectedLibraryId } ?? first
        if !syncSelected || selected.kind == .series && !syncSeriesSelected || selected.kind == .unknown {
            return publish(published(scope, selected, libraries, movie: nil, series: nil, .empty))
        }
        switch selected.kind {
        case .movies: return await syncMovieLibrary(scope, selected, knownLibraries: libraries)
        case .series: return await syncSeriesLibrary(scope, selected, knownLibraries: libraries)
        case .unknown: return state
        }
    }

    private func syncMovies(_ scope: LibraryScope, _ library: LibraryInfo,
                            _ known: [LibraryInfo]) async throws -> LibraryRepositoryState {
        guard scope == bound, scope.permits(library.id) else { return LibraryRepositoryState() }
        await admitted()
        let partition = scope.partition
        // The cache is read first, so a payload it drops (missing or no longer
        // verifying) is not claimed as cached and this sync fetches it again.
        let initial = await store.movies(partition, library.id)
        let cachedVersions = await store.movieVersions(partition, library.id)
        publish(published(scope, library, known, movie: initial.accessor, series: nil, .syncing))

        let plan: MovieBatchSyncPlan
        let answer = try await transport.syncMovieBatches(library.id, cachedVersions: cachedVersions)
        // A job stopped while it waited (its scope unbound, or bound again by a
        // cache clear) stores and publishes nothing more.
        try Task.checkCancellation()
        switch answer {
        case .failure(let failure):
            if case .corrupt(let message, let quarantined, let accessor) = initial {
                return publish(published(scope, library, known, movie: accessor, series: nil,
                                         .corruptRebuilding(message: message, quarantined: quarantined)))
            }
            return publish(await cachedMovieState(scope, library, known, failure))
        case .success(let value):
            plan = value
        }
        await store.deleteMovieBatches(partition, library.id, plan.deletedBatchIds)
        for batchId in Set(plan.staleBatchIds).sorted() {
            try Task.checkCancellation()
            let fetched = try await transport.fetchMovieBatch(library.id, batchId: batchId)
            try Task.checkCancellation()
            switch fetched {
            case .failure(let failure):
                return publish(await cachedMovieState(scope, library, known, failure))
            case .success(let bytes):
                do {
                    try await store.storeMovieBatch(partition, library.id, batchId: batchId,
                                                    serverVersion: plan.serverVersions[batchId], bytes: bytes)
                } catch let error as LibraryCacheError {
                    guard let refusal = Self.refusal(error) else { return state }
                    // What is cached stays readable: an answer the verifier
                    // refuses (a newer server's media variant fails the whole
                    // batch; Android skips the item) fails only this sync.
                    let cached = await store.movies(partition, library.id).accessor
                    return publish(published(scope, library, known, movie: cached, series: nil,
                                             .errorRetryable(message: refusal.message,
                                                             classification: refusal.classification)))
                }
            }
        }
        return publish(await movieFreshState(scope, library, known), completedSync: true)
    }

    private func syncSeries(_ scope: LibraryScope, _ library: LibraryInfo,
                            _ known: [LibraryInfo]) async throws -> LibraryRepositoryState {
        guard scope == bound, scope.permits(library.id) else { return LibraryRepositoryState() }
        await admitted()
        let partition = scope.partition
        let initial = await store.series(partition, library.id)
        let cachedVersions = await store.seriesVersions(partition, library.id)
        publish(published(scope, library, known, movie: nil, series: initial.accessor, .syncing))

        let plan: SeriesBundleSyncPlan
        let answer = try await transport.syncSeriesBundles(library.id, cachedVersions: cachedVersions)
        try Task.checkCancellation()
        switch answer {
        case .failure(let failure):
            if case .corrupt(let message, let quarantined, let accessor) = initial {
                return publish(published(scope, library, known, movie: nil, series: accessor,
                                         .corruptRebuilding(message: message, quarantined: quarantined)))
            }
            return publish(await cachedSeriesState(scope, library, known, failure))
        case .success(let value):
            plan = value
        }
        let staleIds = Set(plan.staleSeriesIds).sorted()
        let stale = Set(staleIds)
        let deletedIds = Set(plan.deletedSeriesIds).sorted()
        let expected = Set(cachedVersions.keys).subtracting(deletedIds).union(staleIds)
        await store.deleteSeriesBundles(partition, library.id, deletedIds)
        var fetched = Set<String>()
        var remaining = await pendingSeriesBundleIds(scope, library, expected: expected, stale: stale,
                                                     serverVersions: plan.serverVersions, fetched: fetched)
        var shown = initial.accessor
        if !remaining.isEmpty {
            let progress = await seriesIncompleteState(scope, library, known, expected: expected, remaining: remaining,
                                                       message: "Loading remaining series bundles.", .retryable,
                                                       syncInProgress: true)
            shown = progress.seriesAccessor
            publish(progress)
        }
        // An answer larger than the session accepts (32 MiB) is asked for
        // again at half the chunk size, which the rest of the sync keeps, so a
        // run of long series neither fails every Retry the same way nor
        // downloads an oversized answer for every chunk. A series too large on
        // its own is left out (the sync ends incomplete with it still to
        // fetch) and the size returns to 16: that series drove it down.
        var unrequested = remaining[...]
        var chunkSize = Self.seriesBundleFetchChunkSize
        var oversized: (message: String, count: Int)?
        var stored = 0
        while !unrequested.isEmpty {
            let chunk = Array(unrequested.prefix(chunkSize))
            try Task.checkCancellation()
            let fetchedChunk = try await transport.fetchSeriesBundles(library.id, seriesIds: chunk)
            try Task.checkCancellation()
            switch fetchedChunk {
            case .failure(.oversized) where chunk.count > 1:
                chunkSize = chunk.count / 2
                continue
            case .failure(.oversized(let message)):
                oversized = (message: message, count: (oversized?.count ?? 0) + 1)
                unrequested = unrequested.dropFirst()
                chunkSize = Self.seriesBundleFetchChunkSize
                continue
            case .failure(let failure):
                return publish(await seriesIncompleteState(scope, library, known, expected: expected, remaining: remaining,
                                                           message: failure.message, failure.classification,
                                                           failed: chunk.count))
            case .success(let bytes):
                do {
                    let kept = try await store.storeSeriesBundles(partition, library.id, requested: chunk,
                                                                  serverVersions: plan.serverVersions, bytes: bytes)
                    fetched.formUnion(kept)
                    remaining = remaining.filter { !kept.contains($0) }
                    unrequested = unrequested.dropFirst(chunk.count)
                } catch let error as LibraryCacheError {
                    guard let refusal = Self.refusal(error) else { return state }
                    return publish(await seriesIncompleteState(scope, library, known, expected: expected,
                                                               remaining: remaining, message: refusal.message,
                                                               refusal.classification, failed: chunk.count))
                }
            }
            stored += 1
            guard !remaining.isEmpty else { continue }
            // Progress after every chunk. The archive is read back (and
            // verified) only after chunks 1, 2, 4, 8, ..., so a long sync
            // reads it a logarithmic number of times, not once per chunk.
            if stored & (stored - 1) == 0 {
                let progress = await seriesIncompleteState(scope, library, known, expected: expected,
                                                           remaining: remaining,
                                                           message: "Loading remaining series bundles.", .retryable,
                                                           syncInProgress: true)
                shown = progress.seriesAccessor
                publish(progress)
            } else {
                publish(seriesProgressState(scope, library, known, accessor: shown, expected: expected,
                                            remaining: remaining, message: "Loading remaining series bundles.",
                                            .retryable, syncInProgress: true))
            }
        }
        let finalRemaining = await pendingSeriesBundleIds(scope, library, expected: expected, stale: stale,
                                                          serverVersions: plan.serverVersions, fetched: fetched)
        if !finalRemaining.isEmpty {
            if let oversized {
                let failure = LibrarySyncFailure.oversized(oversized.message)
                return publish(await seriesIncompleteState(scope, library, known, expected: expected,
                                                           remaining: finalRemaining, message: failure.message,
                                                           failure.classification, failed: oversized.count))
            }
            return publish(await seriesIncompleteState(scope, library, known, expected: expected,
                                                       remaining: finalRemaining,
                                                       message: "Series cache sync is incomplete.", .retryable))
        }
        return publish(await seriesFreshState(scope, library, known, expected: expected), completedSync: true)
    }

    // MARK: States

    private func movieFreshState(_ scope: LibraryScope, _ library: LibraryInfo,
                                 _ known: [LibraryInfo]) async -> LibraryRepositoryState {
        switch await store.movies(scope.partition, library.id) {
        case .loaded(let accessor):
            return published(scope, library, known, movie: accessor, series: nil,
                             accessor.itemCount == 0 ? .empty : .fresh(itemCount: accessor.itemCount))
        case .empty:
            return published(scope, library, known, movie: nil, series: nil, .empty)
        case .corrupt(let message, let quarantined, let accessor):
            return published(scope, library, known, movie: accessor, series: nil,
                             .corruptRebuilding(message: message, quarantined: quarantined))
        }
    }

    private func cachedMovieState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                                  _ failure: LibrarySyncFailure) async -> LibraryRepositoryState {
        switch await store.movies(scope.partition, library.id) {
        case .loaded(let accessor):
            return published(scope, library, known, movie: accessor, series: nil,
                             .staleOffline(message: failure.message, itemCount: accessor.itemCount))
        case .empty:
            return errorState(scope, library, known, failure)
        case .corrupt(let message, let quarantined, let accessor):
            return published(scope, library, known, movie: accessor, series: nil,
                             .corruptRebuilding(message: message, quarantined: quarantined))
        }
    }

    private func cachedSeriesState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                                   _ failure: LibrarySyncFailure) async -> LibraryRepositoryState {
        switch await store.series(scope.partition, library.id) {
        case .loaded(let accessor):
            return published(scope, library, known, movie: nil, series: accessor,
                             .staleOffline(message: failure.message, itemCount: accessor.itemCount))
        case .empty:
            return errorState(scope, library, known, failure)
        case .corrupt(let message, let quarantined, let accessor):
            return published(scope, library, known, movie: nil, series: accessor,
                             .corruptRebuilding(message: message, quarantined: quarantined))
        }
    }

    private func seriesFreshState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                                  expected: Set<String>) async -> LibraryRepositoryState {
        switch await store.series(scope.partition, library.id) {
        case .loaded(let accessor):
            let missing = expected.subtracting(accessor.seriesIds).sorted()
            if !missing.isEmpty {
                return await seriesIncompleteState(scope, library, known, expected: expected, remaining: missing,
                                                   message: "Series cache sync is incomplete.", .retryable)
            }
            let freshness: LibrarySyncFreshness = !expected.isEmpty || accessor.itemCount > 0
                ? .fresh(itemCount: accessor.itemCount) : .empty
            return published(scope, library, known, movie: nil, series: accessor, freshness)
        case .empty:
            if !expected.isEmpty {
                return await seriesIncompleteState(scope, library, known, expected: expected, remaining: expected.sorted(),
                                                   message: "Series cache sync is incomplete.", .retryable)
            }
            return published(scope, library, known, movie: nil, series: nil, .empty)
        case .corrupt(let message, let quarantined, let accessor):
            let missing = expected.subtracting(accessor?.seriesIds ?? []).sorted()
            if !missing.isEmpty {
                return await seriesIncompleteState(scope, library, known, expected: expected, remaining: missing,
                                                   message: message, .retryable, failed: quarantined)
            }
            return published(scope, library, known, movie: nil, series: accessor,
                             .corruptRebuilding(message: message, quarantined: quarantined))
        }
    }

    private func seriesIncompleteState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                                       expected: Set<String>, remaining remainingIds: [String], message: String,
                                       _ classification: LibraryRetryClassification, failed: Int = 0,
                                       syncInProgress: Bool = false) async -> LibraryRepositoryState {
        let accessor = await store.series(scope.partition, library.id).accessor
        return seriesProgressState(scope, library, known, accessor: accessor, expected: expected,
                                   remaining: remainingIds, message: message, classification, failed: failed,
                                   syncInProgress: syncInProgress)
    }

    /// `seriesIncompleteState` over an accessor already read.
    private func seriesProgressState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                                     accessor: SeriesLibraryAccessor?, expected: Set<String>,
                                     remaining remainingIds: [String], message: String,
                                     _ classification: LibraryRetryClassification, failed: Int = 0,
                                     syncInProgress: Bool = false) -> LibraryRepositoryState {
        let remaining = Set(remainingIds).sorted()
        let completed = min(max(expected.count - remaining.count, 0), expected.count)
        let progress = SeriesCacheProgress(message: message, completedBundles: completed, expectedBundles: expected.count,
                                           remainingBundleIds: remaining, itemCount: accessor?.itemCount ?? 0,
                                           classification: classification,
                                           failedBundleCount: min(max(failed, 0), remaining.count),
                                           syncInProgress: syncInProgress)
        return published(scope, library, known, movie: nil, series: accessor, .seriesCacheIncomplete(progress))
    }

    /// What a refused cache write means to a sync; nil when the scope changed
    /// (nothing is published then).
    private static func refusal(_ error: LibraryCacheError)
        -> (message: String, classification: LibraryRetryClassification)? {
        switch error {
        case .notAdmitted: return nil
        case .invalid: return (message: error.message, classification: .invalidResponse)
        case .overBudget: return (message: error.message, classification: .notRetryable)
        case .storage: return (message: error.message, classification: .retryable)
        }
    }

    private func errorState(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                            _ failure: LibrarySyncFailure) -> LibraryRepositoryState {
        published(scope, library, known, movie: nil, series: nil,
                  .errorRetryable(message: failure.message, classification: failure.classification))
    }

    /// The current state with `library` selected and these accessors.
    private func published(_ scope: LibraryScope, _ library: LibraryInfo, _ known: [LibraryInfo],
                           movie: MovieLibraryAccessor?, series: SeriesLibraryAccessor?,
                           _ freshness: LibrarySyncFreshness) -> LibraryRepositoryState {
        var next = state
        next.scope = scope
        // A job can outlive the directory it started with. Publishing
        // one cache must never replace a newer list with that older one.
        if !next.hasLibraryList { next.libraries = known.isEmpty ? [library] : known }
        next.selectedLibraryId = library.id
        next.movieAccessor = movie
        next.seriesAccessor = series
        next.freshness = freshness
        return next
    }

    /// Ids still to fetch: expected but not readable from the cache, or stale
    /// and not yet at the server's version (Android `pendingSeriesBundleIds`).
    private func pendingSeriesBundleIds(_ scope: LibraryScope, _ library: LibraryInfo, expected: Set<String>,
                                        stale: Set<String>, serverVersions: [String: UInt64],
                                        fetched: Set<String>) async -> [String] {
        guard !expected.isEmpty else { return [] }
        let readable = Set(await store.series(scope.partition, library.id).accessor?.seriesIds ?? [])
        let current = await store.seriesVersions(scope.partition, library.id)
        return expected.filter { id in
            let missing = !readable.contains(id)
            let outdated: Bool
            if !stale.contains(id) {
                outdated = false
            } else if let version = serverVersions[id] {
                outdated = current[id] != version
            } else {
                outdated = !fetched.contains(id)
            }
            return missing || outdated
        }.sorted()
    }

    // MARK: Libraries

    /// Revalidate a saved navigation target without changing the catalog
    /// selection or treating an offline cache hit as a current directory.
    func currentLibraries(_ scope: LibraryScope) async throws -> [LibraryInfo] {
        guard bound == scope else { throw NativeRequestError.stale }
        let answer = try await transport.fetchLibraries()
        try Task.checkCancellation()
        guard bound == scope else { throw NativeRequestError.stale }
        guard case .success(let bytes) = answer else { throw NativeRequestError.notReady }
        let libraries = try LibraryWire.libraries(bytes)
        guard Set(libraries.map(\.id)).count == libraries.count else {
            throw LibraryWireError.mismatch("Duplicate library identifier")
        }
        return libraries.filter { scope.permits($0.id) }
    }

    private enum LibraryLoad {
        case online([LibraryInfo])
        case cached([LibraryInfo], LibrarySyncFailure)
        case failed(LibrarySyncFailure)
        case corrupt(String, Int)
    }

    private func checkListRequest(_ request: UUID) throws {
        try Task.checkCancellation()
        guard request == listRequest else { throw CancellationError() }
    }

    private func loadLibraries(_ scope: LibraryScope, request: UUID) async throws -> LibraryLoad {
        let response = try await transport.fetchLibraries()
        try checkListRequest(request)
        switch response {
        case .success(let bytes):
            let libraries: [LibraryInfo]
            do {
                libraries = try LibraryWire.libraries(bytes).filter { scope.permits($0.id) }
            } catch {
                return .failed(.parse((error as? LibraryWireError)?.message ?? "Invalid library list"))
            }
            do {
                try await store.writeLibraryList(scope.partition, bytes)
            } catch LibraryCacheError.notAdmitted {
                return .failed(.parse(LibraryCacheError.notAdmitted.message))
            } catch {
                // Shown, just not cached: a full or unwritable cache costs only offline use.
            }
            return .online(libraries)
        case .failure(let failure):
            return await loadCachedLibraries(scope, failure)
        }
    }

    private func loadCachedLibraries(_ scope: LibraryScope, _ failure: LibrarySyncFailure) async -> LibraryLoad {
        if case .http(let code, _) = failure, [401, 403, 404].contains(code) {
            // The seam already asked the owner to refresh (401) or to verify
            // access again (403); nothing read under this authority stays shown.
            if scope == bound { reset() }
            return .failed(failure)
        }
        guard let bytes = await store.libraryList(scope.partition) else { return .failed(failure) }
        do {
            return .cached(try LibraryWire.libraries(bytes).filter { scope.permits($0.id) }, failure)
        } catch {
            let message = (error as? LibraryWireError)?.message ?? "Invalid cached library list"
            let quarantined = await store.quarantineLibraryList(scope.partition, reason: message) ? 1 : 0
            return .corrupt("Cached library metadata was quarantined and can be rebuilt with Retry.", quarantined)
        }
    }

    // MARK: Cached reads

    /// A library's cached movies, for detail pages: the published accessor
    /// when it is the selected library, otherwise read from the cache.
    func movies(_ scope: LibraryScope, library: String) async -> MovieLibraryAccessor? {
        guard scope == bound, scope.permits(library) else { return nil }
        if state.selectedLibraryId == library, let accessor = state.movieAccessor { return accessor }
        await admitted()
        let accessor = await store.movies(scope.partition, library).accessor
        return scope == bound ? accessor : nil
    }

    /// A library's cached series bundles, for detail pages.
    func series(_ scope: LibraryScope, library: String) async -> SeriesLibraryAccessor? {
        guard scope == bound, scope.permits(library) else { return nil }
        if state.selectedLibraryId == library, let accessor = state.seriesAccessor { return accessor }
        await admitted()
        let accessor = await store.series(scope.partition, library).accessor
        return scope == bound ? accessor : nil
    }

    /// One series' bundle read on its own for a detail page (Android's
    /// occurrence hydration): verified, kept in a small memo, and never written
    /// into the sync cache, so the next sync's versions are unchanged.
    func hydratedSeries(_ scope: LibraryScope, library: String, seriesId: String,
                        current: @MainActor () -> Bool = { true }) async -> LibrarySyncResult<SeriesLibraryAccessor>? {
        guard current(), scope == bound, scope.permits(library) else { return nil }
        let key = scope.partition.grant + "\n" + library + "\n" + seriesId
        if let index = hydrated.firstIndex(where: { $0.key == key }) {
            let entry = hydrated.remove(at: index)
            hydrated.append(entry)
            return .success(entry.accessor)
        }
        let answer: LibrarySyncResult<Data>
        do { answer = try await transport.fetchSeriesBundles(library, seriesIds: [seriesId]) } catch { return nil }
        guard current(), scope == bound else { return nil }
        switch answer {
        case .failure(let failure):
            return .failure(failure)
        case .success(let bytes):
            do {
                let accessor = try await store.verifiedSeries(bytes, library: library, seriesId: seriesId)
                guard current(), scope == bound else { return nil }
                hydrated.removeAll { $0.key == key }
                hydrated.append((key: key, accessor: accessor))
                if hydrated.count > Self.hydratedBundleLimit { hydrated.removeFirst(hydrated.count - Self.hydratedBundleLimit) }
                return .success(accessor)
            } catch let error as LibraryCacheError {
                return .failure(.parse(error.message))
            } catch {
                return .failure(.parse("Invalid series bundle payload"))
            }
        }
    }

    // MARK: Plumbing

    private func admitted() async {
        let gate = self.gate
        await gate?.value
    }

    /// Publishes `next` unless its scope is no longer the bound one or the
    /// work publishing it was stopped (a job `bind` or `unbind` cancelled, a
    /// refresh its owner replaced).
    @discardableResult
    private func publish(_ next: LibraryRepositoryState, completedSync: Bool = false) -> LibraryRepositoryState {
        if let scope = next.scope, scope != bound { return state }
        if Task.isCancelled { return state }
        let complete: Bool = switch next.freshness {
        case .fresh, .empty: completedSync
        default: false
        }
        let listChanged = state.hasLibraryList != next.hasLibraryList || state.libraries != next.libraries
        if listChanged {
            // A withdrawn library cannot deliver even if it is relisted
            // before the last fetch answers.
            for (key, job) in jobs where !key.isListed(in: next) {
                job.task.cancel()
                jobs[key] = nil
            }
        }
        let restored = state.libraryAccessRefused && next.hasLibraryList
        let changed = listChanged || state.movieAccessor !== next.movieAccessor || state.seriesAccessor !== next.seriesAccessor
        state = next
        if restored { catalogDidChange?(nil, false) }
        if changed || complete { catalogDidChange?(next, complete) }
        return next
    }

    /// Concurrent syncs of one library share one job (Android `coalescedLibraryJob`).
    /// A job stops when its scope is unbound; its answers are then dropped.
    private func coalesced(_ key: JobKey,
                           _ work: @escaping @MainActor (LibraryRepository) async throws -> LibraryRepositoryState)
        async -> LibraryRepositoryState {
        guard key.isListed(in: state) else { return state }
        if let job = jobs[key] { return await job.task.value }
        let token = UUID()
        let task = Task { @MainActor [weak self] () -> LibraryRepositoryState in
            guard let self else { return LibraryRepositoryState() }
            defer { if self.jobs[key]?.token == token { self.jobs[key] = nil } }
            guard !Task.isCancelled, self.bound == key.scope, self.jobs[key]?.token == token else {
                return LibraryRepositoryState()
            }
            let probe = PlaybackDiagnostics.shared.begin(.librarySync, classifyUse: true)
            do {
                let result = try await work(self)
                let current = self.bound == key.scope && self.jobs[key]?.token == token && result.scope == key.scope
                probe?.finish(current ? result.freshness.diagnosticOutcome : .cancelled)
                return result
            } catch {
                probe?.finish(error is CancellationError || self.bound != key.scope ? .cancelled : .failed)
                return self.state
            }
        }
        jobs[key] = (token, task)
        return await task.value
    }
}

private extension LibrarySyncFreshness {
    var diagnosticOutcome: PlaybackDiagnostic.Outcome {
        switch self {
        case .fresh, .empty: .completed
        case .syncing, .seriesCacheIncomplete: .pending
        case .staleOffline: .cached
        case .corruptRebuilding, .errorRetryable: .failed
        }
    }
}
