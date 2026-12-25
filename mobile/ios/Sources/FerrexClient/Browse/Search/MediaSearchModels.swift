import CryptoKit
import Foundation

/// Search result organization, independent of the selected Browse library
/// (Android `PhoneSearchResultTab`).
public enum MediaSearchTab: String, Hashable, Sendable, CaseIterable {
    case movies, series

    var label: String {
        switch self {
        case .movies: "Movies"
        case .series: "Series"
        }
    }

    /// The name the shell envelope stores (Android's tab names).
    var envelopeName: String { label }

    init?(envelopeName: String) {
        guard let tab = MediaSearchTab.allCases.first(where: { $0.envelopeName == envelopeName }) else { return nil }
        self = tab
    }
}

/// One page request of text search.
public struct MediaSearchRequest: Hashable, Sendable {
    public let text: String
    public let tab: MediaSearchTab
    public let cursor: String?
}

/// The relevance band shared by a parent result and its matching episodes.
/// The live source takes both this and the UTF-16 ranges from client-core.
public enum MediaSearchSection: String, Hashable, Sendable {
    case titles, people, similarTitles, similarPeople, other

    var label: String {
        switch self {
        case .titles: "Title matches"
        case .people: "Cast & crew matches"
        case .similarTitles: "Similar titles"
        case .similarPeople: "Similar cast & crew names"
        case .other: "Other matches"
        }
    }
}

/// A result whose detail target is known.
public struct MediaSearchResult: Hashable, Sendable {
    public let kind: BrowseMediaKind
    public let media: BrowseID
    public let title: String
    public let subtitle: String
    public let poster: BrowseImageKey?
    public let route: BrowseDetailRoute
    /// The server's group (a series and its matching episodes).
    public let group: String?
    public let isEpisodeMatch: Bool
    /// The relevance band, from the source (U17); nil shows no band heading.
    public let section: MediaSearchSection?
    /// Title highlight ranges in UTF-16 offsets, from the source (U17).
    public let highlights: [Range<Int>]

    public init(kind: BrowseMediaKind, media: BrowseID, title: String, subtitle: String, poster: BrowseImageKey? = nil,
                route: BrowseDetailRoute, group: String? = nil, isEpisodeMatch: Bool = false,
                section: MediaSearchSection? = nil, highlights: [Range<Int>] = []) {
        self.kind = kind
        self.media = media
        self.title = title
        self.subtitle = subtitle
        self.poster = poster
        self.route = route
        self.group = group
        self.isEpisodeMatch = isEpisodeMatch
        self.section = section
        self.highlights = highlights
    }
}

/// A result the library cache could not resolve; it stays visible with its repair.
public struct MediaSearchCacheMiss: Hashable, Sendable {
    public let kind: BrowseMediaKind
    public let media: BrowseID
    public let title: String
    public let message: String
    public let retryable: Bool
    public let attemptedLibraries: [BrowseID]

    public init(kind: BrowseMediaKind, media: BrowseID, title: String, message: String, retryable: Bool,
                attemptedLibraries: [BrowseID]) {
        self.kind = kind
        self.media = media
        self.title = title
        self.message = message
        self.retryable = retryable
        self.attemptedLibraries = attemptedLibraries
    }
}

public enum MediaSearchRow: Hashable, Sendable {
    case resolved(MediaSearchResult)
    case cacheMiss(MediaSearchCacheMiss)

    var kind: BrowseMediaKind {
        switch self {
        case .resolved(let result): result.kind
        case .cacheMiss(let miss): miss.kind
        }
    }

    /// The row's occurrence identity on screen: host-local, not a wire value.
    var key: String {
        let parts: [String] = switch self {
        case .resolved(let result):
            [result.route.library.value, result.group ?? "-", result.kind.rawValue, result.media.value,
             result.isEpisodeMatch ? "episode" : "group"]
        case .cacheMiss(let miss):
            miss.attemptedLibraries.map(\.value).sorted() + [miss.kind.rawValue, miss.media.value, "cache-miss"]
        }
        return "search-row:" + parts.joined(separator: "|")
    }
}

/// One page of results, as the server answered it.
public struct MediaSearchPage: Hashable, Sendable {
    /// The query the server answered; an answer for another query is refused.
    public let query: String
    public let rows: [MediaSearchRow]
    public let staleCache: Bool
    public let nextCursor: String?
    public let totalGroups: Int

    public init(query: String, rows: [MediaSearchRow], staleCache: Bool = false, nextCursor: String? = nil,
                totalGroups: Int? = nil) {
        self.query = query
        self.rows = rows
        self.staleCache = staleCache
        self.nextCursor = nextCursor
        self.totalGroups = totalGroups ?? rows.count
    }
}

public enum MediaSearchFailureKind: String, Hashable, Sendable {
    case http, networkOffline, server, invalidResponse

    var title: String {
        switch self {
        case .networkOffline: "Search is offline"
        case .http: "Search HTTP error"
        case .server: "Server search error"
        case .invalidResponse: "Search response changed"
        }
    }
}

public struct MediaSearchFailure: Hashable, Sendable {
    public let query: String
    public let kind: MediaSearchFailureKind
    public let message: String
    public let retryable: Bool

    public init(query: String, kind: MediaSearchFailureKind, message: String, retryable: Bool) {
        self.query = query
        self.kind = kind
        self.message = message
        self.retryable = retryable
    }
}

/// How a library search ended (Android `MediaSearchOutcome`).
public enum MediaSearchOutcome: Hashable, Sendable {
    case noResults(query: String)
    case results(MediaSearchPage)
    case failure(MediaSearchFailure)

    var query: String {
        switch self {
        case .noResults(let query): query
        case .results(let page): page.query
        case .failure(let failure): failure.query
        }
    }

    var page: MediaSearchPage? {
        if case .results(let page) = self { return page }
        return nil
    }

    var failure: MediaSearchFailure? {
        if case .failure(let failure) = self { return failure }
        return nil
    }
}

public enum MediaSearchPhase: Hashable, Sendable {
    case idle, keepTyping, unavailable, loadingFirst, ready
}

/// One row on screen with its occurrence key.
public struct MediaSearchEntry: Hashable, Sendable, Identifiable {
    public let key: String
    public let row: MediaSearchRow

    public var id: String { key }
}

/// Search as the screen shows it (Android `PhoneSearchState`); accepted
/// outcomes stay in memory and nothing here is executable saved state.
public struct MediaSearchState: Hashable, Sendable {
    public var identity = "unbound"
    public var generation: UInt64 = 0
    public var query = ""
    public var tab = MediaSearchTab.movies
    public var phase = MediaSearchPhase.unavailable
    public var outcome: MediaSearchOutcome?
    public var entries: [MediaSearchEntry] = []
    public var appending = false
    public var appendError: MediaSearchFailure?
    public var nextCursor: String?
    public var canRetry = false
    public var canLoadMore = false

    public init() {}

    /// The retained-viewport key of these results.
    var viewportKey: String { "search:" + identity }

    /// A host-local identity for a query and tab (viewport keys only).
    static func identity(query: String, tab: MediaSearchTab) -> String {
        let text = [query.trimmingCharacters(in: .whitespacesAndNewlines), tab.rawValue, "search"].joined(separator: "\u{1E}")
        let digits = Array("0123456789abcdef")
        return SHA256.hash(data: Data(text.utf8)).map { byte in
            String([digits[Int(byte >> 4)], digits[Int(byte & 0x0F)]])
        }.joined()
    }
}
