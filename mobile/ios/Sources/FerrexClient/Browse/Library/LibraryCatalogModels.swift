import Foundation

/// What a server advertises for prepared library indices (Android
/// `LibraryIndexCapabilities`). Without it, sort and filter controls are
/// disabled with copy; Browse never falls back to sorting cards itself.
public struct LibraryIndexCapabilities: Hashable, Sendable {
    public var schemaVersion: Int
    public var allLibrariesV1: Bool
    public var libraryScopedIndicesV1: Bool
    public var supportedSorts: [String]
    public var supportedFilterModes: [String]
    public var maxMembers: Int

    public init(schemaVersion: Int, allLibrariesV1: Bool, libraryScopedIndicesV1: Bool,
                supportedSorts: [String], supportedFilterModes: [String], maxMembers: Int) {
        self.schemaVersion = schemaVersion
        self.allLibrariesV1 = allLibrariesV1
        self.libraryScopedIndicesV1 = libraryScopedIndicesV1
        self.supportedSorts = supportedSorts
        self.supportedFilterModes = supportedFilterModes
        self.maxMembers = maxMembers
    }

    private var usable: Bool {
        schemaVersion == 1 && allLibrariesV1 && libraryScopedIndicesV1 && maxMembers > 0
            && supportedSorts.count <= 32 && supportedFilterModes.count <= 32
    }

    public var availableSortFields: [BrowseSortField] {
        usable ? BrowseSortField.allCases.filter { supportedSorts.contains($0.rawValue) } : []
    }

    public var availableFilterFields: [BrowseFilterField] {
        usable ? BrowseFilterField.allCases.filter { supportedFilterModes.contains($0.rawValue) } : []
    }

    /// The server can answer `query` exactly.
    public func supports(_ query: LibraryBrowseQuery) -> Bool {
        guard usable, let query = query.canonical() else { return false }
        return availableSortFields.contains(query.sort)
            && Set(supportedFilterModes).isSuperset(of: query.requiredFilterModes)
    }
}

/// Library totals for the applied query.
public struct LibraryIndexCounts: Hashable, Sendable {
    public let total: Int
    public let matched: Int

    public init(total: Int, matched: Int) {
        self.total = total
        self.matched = matched
    }
}

/// One server-prepared order: the query it answers, its counts and its cards
/// in the server's order.
public struct LibraryQueryPage: Hashable, Sendable {
    public let query: LibraryBrowseQuery
    public let counts: LibraryIndexCounts
    public let cards: [BrowseCard]

    public init(query: LibraryBrowseQuery, counts: LibraryIndexCounts, cards: [BrowseCard]) {
        self.query = query
        self.counts = counts
        self.cards = cards
    }
}

/// How a prepared-index read ended (Android `LibraryIndexResult`).
public enum LibraryQueryOutcome: Hashable, Sendable {
    case success(LibraryQueryPage)
    /// The server does not offer this query; the message says why.
    case unsupported(String)
    case failure(String)
    /// The server is still preparing the library's index.
    case preparing(retryAfterSeconds: Int)
    /// The index named items the cache could not resolve.
    case incomplete(matched: Int, resolved: Int, missing: Int)
}

/// The library cache's freshness (Android `LibraryFreshness`).
public enum LibraryFreshness: Hashable, Sendable {
    case empty
    case syncing
    case fresh
    case staleOffline(message: String)
    case seriesCacheIncomplete(message: String, syncInProgress: Bool, paused: Bool)
    case corruptRebuilding(message: String)
    case errorRetryable(message: String, needsSignIn: Bool)
}

/// The cache's freshness and the source's one-line health summary
/// ("1,204 movies · 88 series cached").
public struct LibraryCacheStatus: Hashable, Sendable {
    public let freshness: LibraryFreshness
    public let health: String

    public init(freshness: LibraryFreshness, health: String = "") {
        self.freshness = freshness
        self.health = health
    }

    /// Status copy (Android `LibraryBrowseModels.libraryStatusCopy`).
    public var copy: LibraryStatusCopy {
        func detail(_ text: String) -> String {
            health.isEmpty ? text : health + " " + text
        }
        switch freshness {
        case .empty:
            return LibraryStatusCopy(title: "Library cache is empty",
                detail: detail("Retry to sync libraries, or change server/reset connection if this server is wrong."))
        case .syncing:
            return LibraryStatusCopy(title: "Syncing library cache",
                detail: detail("Movies and series remain usable while cached payloads update."))
        case .fresh:
            return LibraryStatusCopy(title: "Library cache is fresh", detail: detail("Available for this server and user."))
        case .staleOffline(let message):
            return LibraryStatusCopy(title: "Stale/offline library cache", detail: detail("Reason: \(message)"), isStale: true)
        case .seriesCacheIncomplete(let message, let syncInProgress, let paused):
            let title = syncInProgress ? "Loading series cache" : paused ? "Series sync paused" : "Series cache is incomplete"
            let body = syncInProgress ? message
                : "Retry continues the selected series library repair without clearing app data. Reason: \(message)"
            return LibraryStatusCopy(title: title, detail: detail(body), isStale: !syncInProgress && !paused)
        case .corruptRebuilding(let message):
            return LibraryStatusCopy(title: "Corrupt cache needs rebuild", detail: detail(message), isRecoverableError: true)
        case .errorRetryable(let message, let needsSignIn):
            return LibraryStatusCopy(title: needsSignIn ? "Library sync needs sign-in" : "Library sync failed",
                detail: detail(message), isRecoverableError: true)
        }
    }
}

public struct LibraryStatusCopy: Hashable, Sendable {
    public let title: String
    public let detail: String
    public let isStale: Bool
    public let isRecoverableError: Bool

    public init(title: String, detail: String, isStale: Bool = false, isRecoverableError: Bool = false) {
        self.title = title
        self.detail = detail
        self.isStale = isStale
        self.isRecoverableError = isRecoverableError
    }
}

/// The libraries the bound account may browse, in the source's order.
public struct LibraryCatalogSnapshot: Hashable, Sendable {
    public let libraries: [BrowseLibrary]
    public let status: LibraryCacheStatus
    /// Why the list could not be read; libraries may still hold a cached list.
    public let error: String?

    public init(libraries: [BrowseLibrary], status: LibraryCacheStatus, error: String? = nil) {
        self.libraries = libraries
        self.status = status
        self.error = error
    }
}

/// A prepared-index read: what the server advertised (when it was read) and the outcome.
public struct LibraryQueryResponse: Hashable, Sendable {
    public let capabilities: LibraryIndexCapabilities?
    public let outcome: LibraryQueryOutcome
    /// The cache's status after the read, when the source knows it.
    public let status: LibraryCacheStatus?

    public init(capabilities: LibraryIndexCapabilities?, outcome: LibraryQueryOutcome, status: LibraryCacheStatus? = nil) {
        self.capabilities = capabilities
        self.outcome = outcome
        self.status = status
    }
}

/// A library recovery action (Android `LibraryRecoveryActionKeys`) the host can execute.
public enum LibraryRecoveryAction: String, Hashable, Sendable, CaseIterable {
    case repairSeriesCache, clearSelectedCache, clearAllCache, changeServer, resetConnection, diagnostics

    var label: String {
        switch self {
        case .repairSeriesCache: "Repair full series cache"
        case .clearSelectedCache: "Clear selected cache"
        case .clearAllCache: "Clear all cache"
        case .changeServer: "Change server"
        case .resetConnection: "Reset connection"
        case .diagnostics: "Diagnostics"
        }
    }

    var symbol: String {
        switch self {
        case .repairSeriesCache: "wrench.and.screwdriver"
        case .clearSelectedCache, .clearAllCache: "trash"
        case .changeServer: "server.rack"
        case .resetConnection: "arrow.triangle.2.circlepath"
        case .diagnostics: "stethoscope"
        }
    }
}
