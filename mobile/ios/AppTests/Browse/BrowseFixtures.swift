import Foundation
import UIKit
import FerrexPresentationCore
@testable import FerrexClient

/// Deterministic, offline Browse fixtures. The fixture catalog plays the
/// server: it answers each query with whatever order a case scripts, so the
/// cases prove Browse renders the server's order rather than computing one.
enum BrowseFixture {
    /// A canonical UUID per number, as the shared keys require.
    static func id(_ number: Int) -> BrowseID {
        let digits = String(number)
        let text = "6e617669-0000-4000-8000-" + String(repeating: "0", count: max(0, 12 - digits.count)) + digits
        guard let id = BrowseID(text) else { preconditionFailure("Fixture ids are UUIDs") }
        return id
    }

    static let movies = BrowseLibrary(id: id(901), name: "Movies", kind: .movies)
    static let films = BrowseLibrary(id: id(902), name: "Films 4K", kind: .movies)
    static let shows = BrowseLibrary(id: id(903), name: "Shows", kind: .series)

    static func authority(account: String = "account-a", server: String = "server-1", epoch: UInt64 = 1) -> Authority {
        Authority(account: account, server: server, epoch: epoch, corpusRevision: 7)
    }

    /// A server that advertises every sort and filter.
    static let everything = LibraryIndexCapabilities(
        schemaVersion: 1, allLibrariesV1: true, libraryScopedIndicesV1: true,
        supportedSorts: BrowseSortField.allCases.map(\.rawValue),
        supportedFilterModes: BrowseFilterField.allCases.map(\.rawValue), maxMembers: 50_000)

    static func card(_ number: Int, in library: BrowseLibrary, title: String, routed: Bool = true) -> BrowseCard {
        let kind: BrowseMediaKind = library.kind == .movies ? .movie : .series
        let media = id(number)
        return BrowseCard(key: "\(kind.rawValue):\(library.id.value):\(media.value)", title: title, subtitle: "2001",
                          route: routed ? BrowseDetailRoute(kind: kind, media: media, library: library.id) : nil,
                          poster: BrowseImageKey(iid: "poster-\(number)", category: .poster),
                          facts: BrowseCardFacts(year: "2001", runtimeMinutes: 101, genres: ["Drama"]))
    }

    /// Movies in a deliberately non-alphabetical server order.
    static let movieCards = [
        card(1, in: movies, title: "Zodiac"),
        card(2, in: movies, title: "Alien"),
        card(3, in: movies, title: "Memento", routed: false),
        card(4, in: movies, title: "Heat"),
    ]
    static let filmCards = [card(11, in: films, title: "Dune"), card(12, in: films, title: "Arrival")]
    static let showCards = [card(21, in: shows, title: "The Wire")]

    /// Lets queued main-actor work run until `condition` holds (bounded).
    @MainActor
    static func settle(until condition: () -> Bool) async -> Bool {
        for _ in 0..<1_000 {
            if condition() { return true }
            await Task.yield()
        }
        return condition()
    }
}

/// One query the fixture catalog received.
struct BrowseFixtureQuery: Equatable {
    let query: LibraryBrowseQuery
    let library: BrowseID
}

/// A scripted `LibraryCatalog`.
@MainActor
final class BrowseFixtureCatalog: LibraryCatalog {
    var snapshot = LibraryCatalogSnapshot(
        libraries: [BrowseFixture.movies, BrowseFixture.films, BrowseFixture.shows],
        status: LibraryCacheStatus(freshness: .fresh, health: "7 titles cached."))
    var capabilities: LibraryIndexCapabilities? = BrowseFixture.everything
    var cards: [BrowseID: [BrowseCard]] = [
        BrowseFixture.movies.id: BrowseFixture.movieCards,
        BrowseFixture.films.id: BrowseFixture.filmCards,
        BrowseFixture.shows.id: BrowseFixture.showCards,
    ]
    /// The server's answer; by default every card of the library, matched in full.
    var answer: (@MainActor (LibraryBrowseQuery, BrowseLibrary) -> LibraryQueryOutcome)?
    /// Holds the next query until `releaseHeld()`.
    var holdNextQuery = false
    private(set) var queries: [BrowseFixtureQuery] = []
    private(set) var libraryReads = 0
    private(set) var syncRetries = 0
    private var held: [CheckedContinuation<Void, Never>] = []

    var heldCount: Int { held.count }

    func libraries() async -> LibraryCatalogSnapshot {
        libraryReads += 1
        return snapshot
    }

    func query(_ query: LibraryBrowseQuery, in library: BrowseLibrary) async -> LibraryQueryResponse {
        queries.append(BrowseFixtureQuery(query: query, library: library.id))
        if holdNextQuery {
            holdNextQuery = false
            await withCheckedContinuation { continuation in held.append(continuation) }
        }
        let outcome: LibraryQueryOutcome
        if let answer {
            outcome = answer(query, library)
        } else {
            let all = cards[library.id] ?? []
            outcome = .success(LibraryQueryPage(query: query, counts: LibraryIndexCounts(total: all.count, matched: all.count),
                                                cards: all))
        }
        return LibraryQueryResponse(capabilities: capabilities, outcome: outcome)
    }

    func retrySync(_ library: BrowseLibrary?) async {
        syncRetries += 1
    }

    func releaseHeld() {
        let pending = held
        held = []
        for continuation in pending { continuation.resume() }
    }
}

/// An image source that records requests and draws nothing.
@MainActor
final class BrowseFixtureImages: BrowseImageSource {
    private(set) var requests: [BrowseImageKey] = []

    func image(for key: BrowseImageKey) async -> UIImage? {
        requests.append(key)
        return nil
    }
}
