import FerrexPresentationCore

// The host side of a detail page: identity, artwork, metadata and rail
// contents. Actions, their order, availability and copy, and section order and
// activation are Rust's (`DetailPageView`); these values only carry what Rust
// never sees (titles, artwork, credits).

enum DetailTone: Hashable, Sendable {
    case neutral
    case accent
    case success
    case warning
    case muted
}

struct DetailMetadataItem: Hashable, Sendable {
    var label: String
    var tone: DetailTone = .neutral
}

struct DetailFactItem: Hashable, Sendable {
    var label: String
    var value: String
}

/// The page's artwork: a backdrop behind the identity and a poster (an
/// episode's still) beside it.
struct DetailHero: Hashable, Sendable {
    var backdrop: DetailImageRef?
    var poster: DetailImageRef?
    /// The poster slot holds a 16:9 still rather than a 2:3 poster.
    var posterIsStill: Bool = false
}

/// Season and episode coordinates of something that plays.
struct DetailEpisodeCoordinates: Hashable, Sendable {
    var season: UInt32
    var episode: UInt32
}

/// What a Play starts on the server: the movie or episode whose watch progress
/// it reports, and the media file whose ticket and stream it plays.
struct DetailPlaybackSubject: Hashable, Sendable {
    var media: MediaKey
    /// `.movie` or `.episode`.
    var kind: ItemKind
    var library: LibraryKey?
    var file: DetailPlaybackFile
    var series: MediaKey? = nil
}

/// One of the page's play subjects, resolved to what the player starts.
struct DetailPlayable: Hashable, Sendable {
    var target: PlayTarget
    /// The movie or episode `target` plays, with its file.
    var subject: DetailPlaybackSubject
    var title: String
    /// For episodes: labels read "Play S1 E2" (`episodePlayLabel`).
    var coordinates: DetailEpisodeCoordinates?
    /// The progress `target` carries.
    var progress: ProgressFact
}

/// What each `PlaySubject` of the page plays.
struct DetailPlayTargets: Hashable, Sendable {
    var item: DetailPlayable? = nil
    var next: DetailPlayable? = nil
    var first: DetailPlayable? = nil

    subscript(subject: PlaySubject) -> DetailPlayable? {
        switch subject {
        case .item: item
        case .next: next
        case .first: first
        }
    }
}

/// Where an episode card leads.
struct DetailEpisodeLink: Hashable, Sendable {
    var item: ItemKey
    /// The series and the selection to record on it, when both are known.
    var series: ItemKey?
    var selection: SeriesSelection?
}

/// What activating a rail card does (D13: Rust decides whether it activates).
enum DetailRailDestination: Hashable, Sendable {
    case inert
    /// Open an episode's detail above this page.
    case episode(DetailEpisodeLink)
    /// Replace this episode with a sibling (`SeriesNavigation.sibling`).
    case sibling(DetailEpisodeLink)
    /// Select a season on this series page.
    case season(MediaKey)
}

enum DetailRailCard: Hashable, Sendable {
    case poster
    case still
    case profile
    case text
}

enum DetailRailState: Hashable, Sendable {
    case available
    case empty(message: String)
    case unavailable(message: String)
}

struct DetailRailItem: Hashable, Sendable, Identifiable {
    var id: String
    var title: String
    var subtitle: String? = nil
    var badge: String? = nil
    /// Watched share, 0...1.
    var progress: Double? = nil
    var art: DetailImageRef? = nil
    var destination: DetailRailDestination = .inert
    /// The episode this card plays directly, when it is playable.
    var play: DetailPlayable? = nil
    var playLabel: String? = nil
    /// The highlighted card (the selected or current episode).
    var selected: Bool = false
    var personID: Int64? = nil
}

struct DetailRail: Hashable, Sendable, Identifiable {
    var kind: SectionKind
    var title: String
    var card: DetailRailCard
    var state: DetailRailState
    var items: [DetailRailItem]
    /// Rust's activation for this section (D13); inert until projected.
    var activation: RailActivation = .inert

    var id: SectionKind { kind }

    /// The section as Rust reads it: kind, state and count only (I3).
    var section: SectionFact {
        switch state {
        case .available: SectionFact(kind: kind, state: .available(count: UInt32(clamping: items.count)))
        case .empty: SectionFact(kind: kind, state: .empty)
        case .unavailable: SectionFact(kind: kind, state: .unavailable)
        }
    }
}

/// An episode's parent controls (DET-08), with Rust's labels.
struct DetailParentLink: Hashable, Sendable, Identifiable {
    var label: String
    var series: ItemKey
    var selection: SeriesSelection

    var id: String { label }
}

struct DetailSeasonChip: Hashable, Sendable, Identifiable {
    var id: MediaKey
    /// `seasonLabel(number:)`.
    var label: String
    /// `watchBadge(watched:total:inProgress:)`.
    var badge: String?
    var selected: Bool
}

/// A series page's season picker and the selected season's own controls.
struct DetailSeasonSelector: Hashable, Sendable {
    var seasons: [DetailSeasonChip]
    var selected: MediaKey
    var selectedLabel: String
    /// The selected season's playback and watch state, shown to its own `DetailPageHandle`.
    var facts: DetailFacts
    var targets: DetailPlayTargets
    var watchTarget: DetailWatchTarget?
}

struct DetailWatchSummary: Hashable, Sendable {
    var message: String
    /// Watched share, 0...1, when it is known.
    var progress: Double?
    var tone: DetailTone
}

/// A recoverable state shown on the page (DET-06).
struct DetailNotice: Hashable, Sendable, Identifiable {
    var id: String
    var title: String
    var message: String?
    /// Retry re-reads the details (Rust's Retry cache / Retry details action).
    var retriesDetails: Bool
}

struct DetailContent: Hashable, Sendable {
    var kind: DetailKind
    var title: String
    var subtitle: String?
    var overview: String?
    var hero: DetailHero
    var metadata: [DetailMetadataItem]
    var genres: [String]
    var facts: [DetailFactItem]
    /// Rails in the host's order; the model reorders them by Rust's sections.
    var rails: [DetailRail]
    var parents: [DetailParentLink]
    var seasons: DetailSeasonSelector?
    var notices: [DetailNotice]
    /// Series and season watch counts; items use Rust's item note instead.
    var aggregateWatch: DetailWatchSummary?
    /// A missing page's explanation.
    var missingMessage: String?
}

/// One projected page: what the host shows and what Rust is shown.
struct DetailPlan: Hashable, Sendable {
    var content: DetailContent
    var facts: DetailFacts
    var targets: DetailPlayTargets
    var watchTarget: DetailWatchTarget?
}
