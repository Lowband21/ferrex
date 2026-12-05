import Foundation
import FerrexPresentationCore

// What the detail slice knows about a title, as host values.
//
// Seam (U4, then the client data layer, slice 8): these records are filled by a
// `DetailRecordSource`. Until the DTO decision (U4) lands for the detail
// family, only protocol-typed fakes and fixtures fill them; no wire format is
// assumed here. Media identities are UUID strings (`MediaKey`); the planner
// canonicalizes them before anything crosses into Rust.

/// Artwork the image source resolves. `key` is opaque to this slice: the image
/// pipeline (slice 8) defines it; fixtures use any stable string.
struct DetailImageRef: Hashable, Sendable {
    enum Role: Hashable, Sendable {
        case poster
        case backdrop
        case still
        case profile
    }

    var key: String
    var role: Role
}

/// One cast, guest-star or crew credit.
struct DetailCredit: Hashable, Sendable {
    /// Stable within its list (person id, else credit id, else name).
    var id: String
    var name: String
    /// Cast and guests: the character. Crew: the job.
    var role: String? = nil
    /// Cast and guests: known-for department. Crew: department.
    var department: String? = nil
    var profile: DetailImageRef? = nil
}

/// A recommended or similar title. The server sends references without
/// artwork, so they render as text cards (DET-05).
struct DetailRelatedTitle: Hashable, Sendable {
    var tmdbID: Int64? = nil
    var title: String? = nil
}

struct DetailMovie: Hashable, Sendable {
    var id: MediaKey
    var library: LibraryKey? = nil
    var title: String
    var tagline: String? = nil
    var overview: String? = nil
    /// ISO date (`YYYY-MM-DD`) as the server sends it.
    var releaseDate: String? = nil
    var runtimeMinutes: Int? = nil
    var contentRating: String? = nil
    var voteAverage: Double? = nil
    var genres: [String] = []
    var status: String? = nil
    var tmdbID: Int64? = nil
    var fileName: String? = nil
    /// A playable file is known for it.
    var playable: Bool = false
    var poster: DetailImageRef? = nil
    var backdrop: DetailImageRef? = nil
    var cast: [DetailCredit] = []
    var crew: [DetailCredit] = []
    var recommendations: [DetailRelatedTitle] = []
    var similar: [DetailRelatedTitle] = []
}

struct DetailSeries: Hashable, Sendable {
    var id: MediaKey
    var library: LibraryKey? = nil
    var title: String
    var tagline: String? = nil
    var overview: String? = nil
    var firstAirDate: String? = nil
    var lastAirDate: String? = nil
    /// Seasons and episodes the library holds, else the metadata counts.
    var seasonCount: Int? = nil
    var episodeCount: Int? = nil
    var contentRating: String? = nil
    var voteAverage: Double? = nil
    var genres: [String] = []
    var status: String? = nil
    var inProduction: Bool = false
    /// Series watch state is keyed by it on the server (WATCH-02).
    var tmdbID: Int64? = nil
    var poster: DetailImageRef? = nil
    var backdrop: DetailImageRef? = nil
    var cast: [DetailCredit] = []
    var crew: [DetailCredit] = []
    var recommendations: [DetailRelatedTitle] = []
    var similar: [DetailRelatedTitle] = []
}

struct DetailSeason: Hashable, Sendable {
    var id: MediaKey
    /// Zero is Specials.
    var number: UInt32
    var title: String
    var overview: String? = nil
    var airDate: String? = nil
    var episodeCount: Int? = nil
    var runtimeMinutes: Int? = nil
    var poster: DetailImageRef? = nil
    var backdrop: DetailImageRef? = nil
}

struct DetailEpisode: Hashable, Sendable {
    var id: MediaKey
    var library: LibraryKey? = nil
    /// Its series.
    var series: MediaKey
    /// Its season's own identity, when known (explicit Specials included).
    var season: MediaKey? = nil
    var seasonNumber: UInt32
    var episodeNumber: UInt32
    var title: String
    var overview: String? = nil
    var airDate: String? = nil
    var runtimeMinutes: Int? = nil
    var fileName: String? = nil
    /// A playable file is known for it.
    var playable: Bool = false
    var still: DetailImageRef? = nil
    var guestStars: [DetailCredit] = []
    var crew: [DetailCredit] = []
}

/// A series' episodes, or why they could not be read.
enum DetailEpisodes: Hashable, Sendable {
    case available([DetailEpisode])
    case unavailable(message: String)
}

/// One loaded detail page subject.
enum DetailRecord: Hashable, Sendable {
    case movie(DetailMovie)
    case series(DetailSeries, seasons: [DetailSeason], episodes: DetailEpisodes)
    /// A season, with its series when known and its episodes.
    case season(DetailSeason, series: DetailSeries?, episodes: [DetailEpisode])
    /// An episode, with its series when known and its season's other episodes.
    case episode(DetailEpisode, series: DetailSeries?, siblings: [DetailEpisode])
    /// The item is not in the catalog; only recovery is offered.
    case missing(title: String, message: String)
}

/// How current the loaded record is (DET-06).
enum DetailFreshness: Hashable, Sendable {
    case fresh
    /// The library is syncing; cached details stay shown.
    case syncing
    /// Shown from cache while offline.
    case staleOffline(message: String)
    /// The last refresh failed; cached details stay shown.
    case failed(message: String)
}

/// A record read.
enum DetailRecordLoad: Hashable, Sendable {
    case loaded(DetailRecord, freshness: DetailFreshness)
    /// Nothing could be read, not even from cache.
    case failed(message: String)
}

/// Media identities as Rust prints them: lowercase, hyphenated UUIDs. Every
/// key crossing into Rust is a UUID (the generated converters parse it), so
/// identities that are not UUIDs never cross.
enum DetailKey {
    static func canonical(_ id: String) -> MediaKey? {
        UUID(uuidString: id).map { $0.uuidString.lowercased() }
    }
}
