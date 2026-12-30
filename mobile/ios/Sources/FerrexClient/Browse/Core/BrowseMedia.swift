import Foundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// A media, library or collection identity as the shared navigation keys carry
/// it: a canonical lowercase UUID. Rust refuses any other spelling at the FFI
/// boundary (`MediaKey`, `LibraryKey` and `CollectionKey` lift through
/// `Uuid::parse_str` and lower in lowercase), so ids are admitted here, once.
public struct BrowseID: Hashable, Sendable, Codable, CustomStringConvertible {
    public let value: String

    /// Nil for anything that is not a UUID.
    public init?(_ text: String) {
        guard let uuid = UUID(uuidString: text.trimmingCharacters(in: .whitespaces)) else { return nil }
        value = uuid.uuidString.lowercased()
    }

    public init(from decoder: any Decoder) throws {
        let text = try decoder.singleValueContainer().decode(String.self)
        guard let id = BrowseID(text) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not a UUID"))
        }
        self = id
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(value)
    }

    public var description: String { value }
}

/// The kind of a browsed title.
public enum BrowseMediaKind: String, Hashable, Sendable, Codable, CaseIterable {
    case movie, series, season, episode

    var itemKind: ItemKind {
        switch self {
        case .movie: .movie
        case .series: .series
        case .season: .season
        case .episode: .episode
        }
    }
}

/// The typed hand-off from a Browse, Home or Search card to a detail page:
/// the shared navigation's `ItemKey`, built only from admitted ids.
public struct BrowseDetailRoute: Hashable, Sendable {
    public let kind: BrowseMediaKind
    public let media: BrowseID
    /// A season's or episode's series, when the source knows it.
    public let series: BrowseID?
    /// The library the item belongs to. Android opens details only with a
    /// resolved library; sources leave the route out until they have one.
    public let library: BrowseID

    public init(kind: BrowseMediaKind, media: BrowseID, series: BrowseID? = nil, library: BrowseID) {
        self.kind = kind
        self.media = media
        self.series = series
        self.library = library
    }

    /// The navigation identity the shell opens (`Surface.detail(item:)`).
    public var item: ItemKey {
        ItemKey(kind: kind.itemKind, media: media.value, series: series?.value, library: library.value)
    }
}

/// One artwork request: the server's image id and what it shows.
public struct BrowseImageKey: Hashable, Sendable {
    public enum Category: String, Hashable, Sendable {
        case poster, backdrop, episode
    }

    public let iid: String
    public let category: Category

    public init(iid: String, category: Category) {
        self.iid = iid
        self.category = category
    }
}

/// Movies or series: a library's kind, and the Browse tab it selects.
public enum BrowseLibraryKind: String, Hashable, Sendable, Codable, CaseIterable {
    case movies, series

    var label: String {
        switch self {
        case .movies: "Movies"
        case .series: "Series"
        }
    }

    var shellTab: ShellTab {
        switch self {
        case .movies: .movies
        case .series: .series
        }
    }

    init(_ tab: ShellTab) {
        switch tab {
        case .movies: self = .movies
        case .series: self = .series
        }
    }
}

/// A library the bound account may browse.
public struct BrowseLibrary: Hashable, Sendable, Identifiable {
    public let id: BrowseID
    public let name: String
    public let kind: BrowseLibraryKind

    public init(id: BrowseID, name: String, kind: BrowseLibraryKind) {
        self.id = id
        self.name = name
        self.kind = kind
    }
}

/// Facts already present in the source's cache for the Wide layout; never
/// fetched per displayed card.
public struct BrowseCardFacts: Hashable, Sendable {
    public let year: String?
    public let runtimeMinutes: Int?
    public let genres: [String]
    public let synopsis: String?

    public init(year: String? = nil, runtimeMinutes: Int? = nil, genres: [String] = [], synopsis: String? = nil) {
        self.year = year
        self.runtimeMinutes = runtimeMinutes
        self.genres = genres
        self.synopsis = synopsis
    }

    /// "2019 · 128 min · Drama, Thriller", or nil when nothing is known.
    var line: String? {
        var parts: [String] = []
        if let year, !year.isEmpty { parts.append(year) }
        if let runtimeMinutes, runtimeMinutes > 0 { parts.append("\(runtimeMinutes) min") }
        if !genres.isEmpty { parts.append(genres.prefix(3).joined(separator: ", ")) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// Episode watch counts for a series or season card.
public struct BrowseWatchCounts: Hashable, Sendable {
    public let watched: UInt32
    public let total: UInt32
    public let inProgress: UInt32

    public init(watched: UInt32, total: UInt32, inProgress: UInt32) {
        self.watched = watched
        self.total = total
        self.inProgress = inProgress
    }

    /// The shared badge copy (`watch_badge`), never re-derived in Swift.
    var badge: String? { watchBadge(watched: watched, total: total, inProgress: inProgress) }
}

/// One card in a library grid. `key` is its stable occurrence identity: the
/// grid's scroll identity and the viewport anchor's item.
public struct BrowseCard: Hashable, Sendable, Identifiable {
    public let key: String
    public let title: String
    public let subtitle: String
    /// Nil when details cannot open yet; the card shows as unavailable.
    public let route: BrowseDetailRoute?
    public let poster: BrowseImageKey?
    public let backdrop: BrowseImageKey?
    public let facts: BrowseCardFacts?
    public let watch: BrowseWatchCounts?
    /// Populated only for titles joined to a prepared library order.
    var libraryMetadata: LibraryCardMetadata?

    public init(key: String, title: String, subtitle: String, route: BrowseDetailRoute?,
                poster: BrowseImageKey? = nil, backdrop: BrowseImageKey? = nil,
                facts: BrowseCardFacts? = nil, watch: BrowseWatchCounts? = nil) {
        self.key = key
        self.title = title
        self.subtitle = subtitle
        self.route = route
        self.poster = poster
        self.backdrop = backdrop
        self.facts = facts
        self.watch = watch
    }

    public var id: String { key }
}

/// The two Browse layouts (Android `PhoneLibraryViewMode`).
public enum BrowseLayout: String, Hashable, Sendable, Codable, CaseIterable {
    case wide, posters

    var label: String {
        switch self {
        case .wide: "Wide"
        case .posters: "Posters"
        }
    }

    var symbol: String {
        switch self {
        case .wide: "rectangle.grid.1x2"
        case .posters: "rectangle.grid.3x2"
        }
    }

    var shellLayout: ShellLayout {
        switch self {
        case .wide: .wide
        case .posters: .posters
        }
    }

    init(_ layout: ShellLayout) {
        switch layout {
        case .wide: self = .wide
        case .posters: self = .posters
        }
    }
}
