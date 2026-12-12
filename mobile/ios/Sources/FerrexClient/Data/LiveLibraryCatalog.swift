import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// Browse's libraries from library sync (LIB-01, LIB-02, LIB-04, LIB-10).
///
/// - `libraries()` lists the permitted movie and series libraries with the
///   cache's status as soon as the list is read (the selected library syncs
///   behind it); a kind this client does not know is never listed.
/// - `query` syncs a movie library (Android syncs the selected movie library
///   when Libraries shows it; series Browse reads no archive), then reads the
///   server's prepared order from the catalog index and joins it to the cache
///   (`LiveLibraryIndex`). Browse never sorts or filters cards itself.
/// - `retrySync` syncs the library again: a series library's whole archive.
@MainActor
final class LiveLibraryCatalog: LibraryCatalog {
    private weak var data: LiveClientData?
    private let index = LiveLibraryIndex()

    init(data: LiveClientData) {
        self.data = data
    }

    func libraries() async -> LibraryCatalogSnapshot {
        guard let data, let scope = data.scope else {
            return LibraryCatalogSnapshot(libraries: [], status: LibraryCacheStatus(freshness: .empty),
                                          error: "Sign in to browse libraries.")
        }
        let binding = data.readBinding
        let probe = binding != nil
            ? PlaybackDiagnostics.shared.begin(.libraryVisible, classifyUse: true) : nil
        await data.librariesListed()
        let state = data.repository.state
        guard let binding, data.readBinding == binding, state.scope == scope else {
            probe?.finish(.cancelled)
            return LibraryCatalogSnapshot(libraries: [], status: LibraryCacheStatus(freshness: .syncing))
        }
        let libraries = state.libraries.compactMap(Self.browseLibrary)
        var error: String?
        if libraries.isEmpty {
            switch state.freshness {
            case .errorRetryable(let message, _), .corruptRebuilding(let message, _): error = message
            default: break
            }
        }
        probe?.finish(error == nil ? .completed : .failed)
        return LibraryCatalogSnapshot(libraries: libraries, status: state.freshness.cacheStatus, error: error)
    }

    func query(_ query: LibraryBrowseQuery, in library: BrowseLibrary) async -> LibraryQueryResponse {
        guard let data, let binding = data.readBinding, binding.scope.permits(library.id.value) else {
            return LibraryQueryResponse(capabilities: nil, outcome: .failure("This library is not available to this account."))
        }
        let scope = binding.scope
        let probe = PlaybackDiagnostics.shared.begin(.libraryPage, classifyUse: true)
        let repository = data.repository
        if library.kind == .movies,
           let info = repository.state.libraries.first(where: { $0.id == library.id.value && $0.kind == .movies }) {
            await repository.syncMovieLibrary(scope, info)
        }
        guard data.readBinding == binding else {
            probe?.finish(.cancelled)
            return LibraryQueryResponse(capabilities: nil, outcome: .failure(ClientCoreReadFailure.transport(.stale).message))
        }
        let read = await index.read(query, in: library, data: data, binding: binding, timing: probe)
        guard data.readBinding == binding else {
            return LibraryQueryResponse(capabilities: nil, outcome: .failure(ClientCoreReadFailure.transport(.stale).message))
        }
        return LibraryQueryResponse(capabilities: read.capabilities, outcome: read.outcome,
                                    status: status(of: library, in: scope))
    }

    func retrySync(_ library: BrowseLibrary?) async {
        guard let data, let scope = data.scope else { return }
        let repository = data.repository
        guard let library, let info = repository.state.libraries.first(where: { $0.id == library.id.value }) else {
            await repository.refreshLibraries(scope)
            return
        }
        switch info.kind {
        case .movies: await repository.syncMovieLibrary(scope, info)
        case .series: await repository.syncSeriesLibrary(scope, info)
        case .unknown: await repository.refreshLibraries(scope)
        }
    }

    /// The selected library's freshness, else empty (Android).
    private func status(of library: BrowseLibrary, in scope: LibraryScope) -> LibraryCacheStatus {
        let state = data?.repository.state
        guard let state, state.scope == scope, state.selectedLibraryId == library.id.value else {
            return LibrarySyncFreshness.empty.cacheStatus
        }
        return state.freshness.cacheStatus
    }

    static func browseLibrary(_ info: LibraryInfo) -> BrowseLibrary? {
        guard let id = BrowseID(info.id) else { return nil }
        switch info.kind {
        case .movies: return BrowseLibrary(id: id, name: info.name, kind: .movies)
        case .series: return BrowseLibrary(id: id, name: info.name, kind: .series)
        case .unknown: return nil
        }
    }
}

extension LibrarySyncFreshness {
    /// Browse's status: the freshness and Android's cache-health summary.
    var cacheStatus: LibraryCacheStatus {
        LibraryCacheStatus(freshness: browse, health: healthSummary)
    }

    var browse: LibraryFreshness {
        switch self {
        case .empty: .empty
        case .syncing: .syncing
        case .fresh: .fresh
        case .staleOffline(let message, _): .staleOffline(message: message)
        case .seriesCacheIncomplete(let progress):
            .seriesCacheIncomplete(message: progress.message, syncInProgress: progress.syncInProgress, paused: false)
        case .corruptRebuilding(let message, _): .corruptRebuilding(message: message)
        case .errorRetryable(let message, let classification):
            .errorRetryable(message: message, needsSignIn: classification == .authRequired)
        }
    }

    /// Android `cacheHealthSummary()`.
    var healthSummary: String {
        switch self {
        case .empty:
            "Cached 0 item(s); expected, pending, and failed counts are unknown until sync completes."
        case .syncing:
            "Syncing selected library cache; cached, expected, pending, and failed counts are updating."
        case .fresh(let count):
            "Cached \(count)/\(count) expected item(s); pending 0; failed 0."
        case .staleOffline(_, let count):
            "Cached \(count) item(s); expected, pending, and failed counts are unknown while offline/stale."
        case .seriesCacheIncomplete(let progress):
            "Cached \(progress.itemCount) item(s); series bundles cached \(progress.completedBundles)/"
                + "\(progress.expectedBundles) expected; pending \(progress.remainingBundleIds.count); "
                + "failed \(max(progress.failedBundleCount, 0))."
        case .corruptRebuilding(_, let quarantined):
            "Quarantined \(quarantined) corrupt payload(s); cached and expected counts may be partial until Retry rebuilds."
        case .errorRetryable(_, let classification):
            "Sync request failed (\(classification.name)); cached, expected, and pending counts are unavailable."
        }
    }
}

extension LibraryRetryClassification {
    /// Android's enum names, as its summaries print them.
    var name: String {
        switch self {
        case .retryable: "Retryable"
        case .authRequired: "AuthRequired"
        case .notFound: "NotFound"
        case .notRetryable: "NotRetryable"
        case .invalidResponse: "InvalidResponse"
        }
    }
}
