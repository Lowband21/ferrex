import Foundation
import FerrexConnectFfi
import FerrexFoundation

/// A search can navigate directly from the hydrated, grant-checked server
/// cards even when Browse has not cached the corresponding library.
@MainActor
final class LiveSearch: SearchService {
    private weak var data: LiveClientData?

    init(data: LiveClientData) {
        self.data = data
    }

    var supportsDiscovery: Bool { false }

    func discover(_ text: String) async -> MediaSearchOutcome {
        Self.failure(text, FeatureRequestError.Unsupported)
    }

    func search(_ request: MediaSearchRequest) async -> MediaSearchOutcome {
        let text = request.text.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            guard let data, let session = data.featureSession else { throw NativeRequestError.notReady }
            let query = SearchQuery(text: text, tab: request.tab == .movies ? .movie : .series,
                                    libraries: [], pageSize: 50, cursor: request.cursor)
            let handle = try SearchRequestHandle(grant: session.grant, query: query)
            return try await data.feature(handle.request(), in: session) { answer in
                let page = try handle.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                if page.totalGroups == 0 { return .noResults(query: page.query) }
                var rows = [MediaSearchRow]()
                for group in page.groups {
                    rows.append(try group.parent.row(in: group, child: false))
                    for episode in group.episodes { rows.append(try episode.row(in: group, child: true)) }
                }
                return .results(MediaSearchPage(query: page.query, rows: rows, nextCursor: page.nextCursor,
                                                totalGroups: Int(page.totalGroups)))
            }
        } catch {
            return Self.failure(text, error)
        }
    }

    private static func failure(_ query: String, _ error: Error) -> MediaSearchOutcome {
        func failed(_ kind: MediaSearchFailureKind, _ message: String, retry: Bool = false) -> MediaSearchOutcome {
            .failure(MediaSearchFailure(query: query, kind: kind, message: message, retryable: retry))
        }
        switch error {
        case is FeatureRequestError:
            return failed(.invalidResponse, "Check the search text and try again.")
        case ResponseError.Unauthorized, ResponseError.Forbidden:
            return failed(.http, "Search is unavailable for this account.")
        case ResponseError.Conflict:
            return failed(.invalidResponse, "Search results changed. Start a new search.")
        case ResponseError.Malformed, ResponseError.TooLarge:
            return failed(.invalidResponse, "The server returned an incomplete search page.", retry: true)
        case ResponseError.Busy, ResponseError.ServerFailure, ResponseError.Preparing:
            return failed(.server, "Search is temporarily unavailable.", retry: true)
        case is ResponseError:
            return failed(.http, "The server could not run this search.")
        default:
            return failed(.networkOffline, "Reconnect and retry your search.", retry: true)
        }
    }
}

private extension SearchCard {
    func row(in group: SearchGroup, child: Bool) throws -> MediaSearchRow {
        guard let route = route.detailRoute else { throw ResponseError.Malformed }
        let section: MediaSearchSection = switch group.section {
        case .titles: .titles
        case .people: .people
        case .similarTitles: .similarTitles
        case .similarPeople: .similarPeople
        case .other: .other
        }
        let poster = posterId.map { BrowseImageKey(iid: $0, category: child ? .episode : .poster) }
        return .resolved(MediaSearchResult(kind: route.kind, media: route.media, title: title, subtitle: subtitle,
                                           poster: poster, route: route, group: group.id, isEpisodeMatch: child,
                                           section: section, highlights: highlights.map { Int($0.start)..<Int($0.end) }))
    }
}
