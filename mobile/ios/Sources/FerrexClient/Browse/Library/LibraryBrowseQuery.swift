import CryptoKit
import Foundation

/// A server-prepared sort (Android `BrowseSortField`; `rawValue` is the wire name).
public enum BrowseSortField: String, Hashable, Sendable, Codable, CaseIterable {
    case title
    case dateAdded = "date_added"
    case createdAt = "created_at"
    case releaseDate = "release_date"
    case lastWatched = "last_watched"
    case rating
    case runtime
    case popularity
    case bitrate
    case fileSize = "file_size"
    case contentRating = "content_rating"
    case resolution

    /// The phone editor's order (Android `PhoneBrowseSortFields`).
    public static let phoneOrder: [BrowseSortField] = [
        .dateAdded, .createdAt, .title, .releaseDate, .rating, .runtime,
        .fileSize, .resolution, .lastWatched, .popularity, .bitrate, .contentRating,
    ]

    /// Only an explicit change of field chooses this; restoration keeps the stored pair.
    public var defaultDirection: BrowseSortDirection {
        switch self {
        case .title, .contentRating: .ascending
        default: .descending
        }
    }

    public var label: String {
        switch self {
        case .dateAdded: "Date Added"
        case .createdAt: "File Created"
        case .title: "Title"
        case .releaseDate: "Release Year"
        case .rating: "Rating"
        case .runtime: "Runtime"
        case .fileSize: "File Size"
        case .resolution: "Resolution"
        case .lastWatched: "Last Watched"
        case .popularity: "Popularity"
        case .bitrate: "Bitrate"
        case .contentRating: "Parental Rating"
        }
    }

    public func directionLabel(_ direction: BrowseSortDirection) -> String {
        let labels: (String, String) = switch self {
        case .title: ("A–Z", "Z–A")
        case .contentRating: ("Least restrictive first", "Most restrictive first")
        case .dateAdded: ("Least recently added", "Most recently added")
        case .createdAt: ("Oldest files first", "Newest files first")
        case .releaseDate: ("Oldest first", "Newest first")
        case .lastWatched: ("Least recently watched", "Most recently watched")
        case .rating: ("Lowest rated first", "Highest rated first")
        case .runtime: ("Shortest first", "Longest first")
        case .popularity: ("Least popular first", "Most popular first")
        case .bitrate: ("Lowest bitrate first", "Highest bitrate first")
        case .fileSize: ("Smallest first", "Largest first")
        case .resolution: ("Lowest resolution first", "Highest resolution first")
        }
        return direction == .ascending ? labels.0 : labels.1
    }

    /// Series libraries have no file-created or runtime order.
    public func visible(for kind: BrowseLibraryKind) -> Bool {
        switch kind {
        case .movies: true
        case .series: self != .createdAt && self != .runtime
        }
    }
}

public enum BrowseSortDirection: String, Hashable, Sendable, Codable, CaseIterable {
    case ascending, descending

    var arrow: String { self == .ascending ? "↑" : "↓" }
}

/// A filter the server must advertise before Browse offers it (`rawValue` is its capability name).
public enum BrowseFilterField: String, Hashable, Sendable, CaseIterable {
    case mediaType = "media_type"
    case genres = "genres_any"
    case year = "year_range"
    case rating = "rating_range"
    case resolution = "resolution_range"
    case watchStatus = "watch_status"
    case search = "title_overview_search"
    case contentRatings = "content_ratings_any"

    var title: String {
        switch self {
        case .mediaType: "Media type"
        case .genres: "Genres"
        case .contentRatings: "Parental rating"
        case .year: "Year"
        case .rating: "Rating"
        case .resolution: "Resolution"
        case .watchStatus: "Watch status"
        case .search: "Title or overview"
        }
    }
}

/// The server's watch-status filter, including the structured recent-days variant.
public enum BrowseWatchStatus: Hashable, Sendable, Codable {
    case unwatched
    case inProgress
    case completed
    case recentlyWatched(days: Int)
}

/// An inclusive range in the server's units (years, rating tenths, pixel heights).
public struct BrowseScalarRange: Hashable, Sendable, Codable {
    public var min: Int
    public var max: Int

    public init(min: Int, max: Int) {
        self.min = min
        self.max = max
    }
}

/// Genre names the server's filter accepts (source-correlated with
/// ferrex-model's `UiGenre`); names, not live facets.
public enum BrowseGenre: String, Hashable, Sendable, CaseIterable {
    case action = "Action", adventure = "Adventure", animation = "Animation", comedy = "Comedy", crime = "Crime"
    case documentary = "Documentary", drama = "Drama", family = "Family", fantasy = "Fantasy", history = "History"
    case horror = "Horror", music = "Music", mystery = "Mystery", romance = "Romance"
    case scienceFiction = "Science Fiction", thriller = "Thriller", war = "War", western = "Western"
    case actionAdventure = "Action & Adventure", kids = "Kids", news = "News", reality = "Reality"
    case sciFiFantasy = "Sci-Fi & Fantasy", soap = "Soap", talk = "Talk", warPolitics = "War & Politics"

    /// The name a query carries.
    public var queryName: String { rawValue.lowercased() }

    public static func choices(for kind: BrowseLibraryKind?) -> [BrowseGenre] {
        switch kind {
        case .movies:
            [.action, .adventure, .animation, .comedy, .crime, .documentary, .drama, .family,
             .fantasy, .history, .horror, .music, .mystery, .romance, .scienceFiction, .thriller, .war, .western]
        case .series:
            [.actionAdventure, .animation, .comedy, .crime, .documentary, .drama, .family,
             .kids, .mystery, .news, .reality, .sciFiFantasy, .soap, .talk, .warPolitics, .western]
        case nil:
            []
        }
    }
}

/// A Browse sort and filter selection (Android `LibraryBrowseQuery`). It is
/// presentation state only: the catalog's server prepares the order, and Browse
/// never sorts or filters cards itself (LIB-04).
public struct LibraryBrowseQuery: Hashable, Sendable, Codable {
    public var sort: BrowseSortField
    public var direction: BrowseSortDirection
    /// Lower-cased genre names. A set: the wire's canonical order belongs to
    /// the data layer (U17), and equality here never depends on order.
    public var genres: Set<String>
    public static let parentalRatingChoices = ["TV-Y", "G", "TV-G", "TV-Y7", "TV-Y7-FV", "PG", "TV-PG",
                                                "PG-13", "TV-14", "R", "TV-MA", "NC-17", "OTHER", "UNRATED"]
    // Older persisted queries have no classification selection.
    private var selectedContentRatings: Set<String>?
    public var contentRatings: Set<String> {
        get { selectedContentRatings ?? [] }
        set { selectedContentRatings = newValue.isEmpty ? nil : newValue }
    }
    public var yearRange: BrowseScalarRange?
    public var ratingRange: BrowseScalarRange?
    public var resolutionRange: BrowseScalarRange?
    public var watchStatus: BrowseWatchStatus?
    public var search: String?

    public init(sort: BrowseSortField = .title, direction: BrowseSortDirection = .ascending,
                genres: Set<String> = [], contentRatings: Set<String> = [], yearRange: BrowseScalarRange? = nil,
                ratingRange: BrowseScalarRange? = nil, resolutionRange: BrowseScalarRange? = nil,
                watchStatus: BrowseWatchStatus? = nil, search: String? = nil) {
        self.sort = sort
        self.direction = direction
        self.genres = genres
        self.selectedContentRatings = contentRatings.isEmpty ? nil : contentRatings
        self.yearRange = yearRange
        self.ratingRange = ratingRange
        self.resolutionRange = resolutionRange
        self.watchStatus = watchStatus
        self.search = search
    }

    /// Choosing another field picks its default direction; the same field keeps the pair.
    public func withSelectedSort(_ field: BrowseSortField) -> LibraryBrowseQuery {
        guard field != sort else { return self }
        var next = self
        next.sort = field
        next.direction = field.defaultDirection
        return next
    }

    /// The normalized query, or nil when a bound is out of range.
    public func canonical() -> LibraryBrowseQuery? {
        var value = self
        value.contentRatings = Set(contentRatings.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).uppercased() })
        guard value.contentRatings.isSubset(of: Self.parentalRatingChoices) else { return nil }
        value.genres = Set(genres.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
        let trimmed = search?.trimmingCharacters(in: .whitespacesAndNewlines)
        value.search = (trimmed?.isEmpty ?? true) ? nil : trimmed
        guard value.genres.count <= 100,
              value.genres.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 200 }) else { return nil }
        func valid(_ range: BrowseScalarRange?, _ maximum: Int) -> Bool {
            guard let range else { return true }
            return range.min >= 0 && range.min <= range.max && range.max <= maximum
        }
        guard valid(value.yearRange, 9999), valid(value.ratingRange, 100), valid(value.resolutionRange, 65535) else { return nil }
        if let search = value.search, search.utf8.count > 512 { return nil }
        if case .recentlyWatched(let days) = value.watchStatus, !(1...36500).contains(days) { return nil }
        return value
    }

    /// The filter capabilities the server must advertise to answer this query.
    public var requiredFilterModes: Set<String> {
        var modes: Set<String> = [BrowseFilterField.mediaType.rawValue]
        if !contentRatings.isEmpty { modes.insert(BrowseFilterField.contentRatings.rawValue) }
        if !genres.isEmpty { modes.insert(BrowseFilterField.genres.rawValue) }
        if yearRange != nil { modes.insert(BrowseFilterField.year.rawValue) }
        if ratingRange != nil { modes.insert(BrowseFilterField.rating.rawValue) }
        if resolutionRange != nil { modes.insert(BrowseFilterField.resolution.rawValue) }
        if watchStatus != nil { modes.insert(BrowseFilterField.watchStatus.rawValue) }
        if let search, !search.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            modes.insert(BrowseFilterField.search.rawValue)
        }
        return modes
    }

    /// Applied filter groups, as the header badge counts them.
    public var activeFilterCount: Int { requiredFilterModes.count - 1 }

    /// A stable, host-local identity for viewport keys (persisted in the shell
    /// envelope, so never Swift's per-process `hashValue`). It is not a wire
    /// value and is not shared with other clients.
    public var identityKey: String {
        let query = canonical() ?? self
        func range(_ value: BrowseScalarRange?) -> String { value.map { "\($0.min)-\($0.max)" } ?? "-" }
        let watch: String = switch query.watchStatus {
        case nil: "-"
        case .unwatched: "unwatched"
        case .inProgress: "in_progress"
        case .completed: "completed"
        case .recentlyWatched(let days): "recent:\(days)"
        }
        var text = [
            query.sort.rawValue, query.direction.rawValue, query.genres.sorted().joined(separator: "\u{1F}"),
            range(query.yearRange), range(query.ratingRange), range(query.resolutionRange), watch, query.search ?? "",
        ].joined(separator: "\u{1E}")
        if !query.contentRatings.isEmpty { text = query.contentRatings.sorted().joined(separator: ",") + "\u{1E}" + text }
        let digits = Array("0123456789abcdef")
        return SHA256.hash(data: Data(text.utf8)).map { byte in
            String([digits[Int(byte >> 4)], digits[Int(byte & 0x0F)]])
        }.joined()
    }
}

/// The applied query, the staged draft, and the draft's raw text buffers.
public struct LibraryBrowseSelection: Hashable, Sendable, Codable {
    public var applied: LibraryBrowseQuery
    public var draft: LibraryBrowseQuery
    /// Incomplete text the user is still typing; never a query until it parses.
    public var inputs: LibraryBrowseDraftInputs?

    public init(applied: LibraryBrowseQuery = LibraryBrowseQuery(), draft: LibraryBrowseQuery? = nil,
                inputs: LibraryBrowseDraftInputs? = nil) {
        self.applied = applied
        self.draft = draft ?? applied
        self.inputs = inputs
    }

    /// Nil when a stored selection is out of bounds.
    public func canonical() -> LibraryBrowseSelection? {
        guard let applied = applied.canonical(), let draft = draft.canonical() else { return nil }
        if let inputs, !inputs.withinStoredBounds { return nil }
        return LibraryBrowseSelection(applied: applied, draft: draft, inputs: inputs)
    }
}
