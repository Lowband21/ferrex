import Foundation
@testable import FerrexClient

extension BrowseFixture {
    static func result(_ number: Int, _ title: String, kind: BrowseMediaKind = .movie,
                       section: MediaSearchSection? = nil) -> MediaSearchRow {
        let library = kind == .series ? shows : movies
        return .resolved(MediaSearchResult(kind: kind, media: id(number), title: title, subtitle: "2001",
                                           route: BrowseDetailRoute(kind: kind, media: id(number), library: library.id),
                                           group: "group-\(number)", section: section))
    }

    static func page(_ query: String, _ rows: [MediaSearchRow], next: String? = nil, total: Int? = nil) -> MediaSearchOutcome {
        .results(MediaSearchPage(query: query, rows: rows, nextCursor: next, totalGroups: total))
    }
}

/// A scripted `SearchService`.
@MainActor
final class BrowseFixtureSearch: SearchService {
    var supportsDiscovery = true
    var answer: (@MainActor (MediaSearchRequest) -> MediaSearchOutcome)?
    var discoverAnswer: (@MainActor (String) -> MediaSearchOutcome)?
    var changeAnswer: (@MainActor (String, UUID, String) -> MediaSearchOutcome)?
    private(set) var changes: [String] = []
    var holdNext = false
    private(set) var requests: [MediaSearchRequest] = []
    private(set) var discoveries: [String] = []
    private var held: [CheckedContinuation<Void, Never>] = []

    var heldCount: Int { held.count }

    func search(_ request: MediaSearchRequest) async -> MediaSearchOutcome {
        requests.append(request)
        await holdIfAsked()
        if let answer { return answer(request) }
        return .noResults(query: request.text)
    }

    func discover(_ text: String) async -> MediaSearchOutcome {
        discoveries.append(text)
        await holdIfAsked()
        if let discoverAnswer { return discoverAnswer(text) }
        return .noResults(query: text)
    }

    func followUp(_ text: String, review: UUID, instruction: String) async -> MediaSearchOutcome {
        changes.append(instruction)
        await holdIfAsked()
        guard let changeAnswer else { return .noResults(query: text) }
        return changeAnswer(text, review, instruction)
    }

    func releaseHeld() {
        let pending = held
        held = []
        for continuation in pending { continuation.resume() }
    }

    private func holdIfAsked() async {
        guard holdNext else { return }
        holdNext = false
        await withCheckedContinuation { continuation in held.append(continuation) }
    }
}
