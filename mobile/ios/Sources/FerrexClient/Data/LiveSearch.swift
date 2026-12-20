import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation

/// A search can navigate directly from the hydrated, grant-checked server
/// cards even when Browse has not cached the corresponding library.
@MainActor
@Observable
final class LiveSearch: SearchService {
    private weak var data: LiveClientData?

    init(data: LiveClientData) {
        self.data = data
    }


    // Probe support once in a ready interval. A 404, a playback-only session
    // or a disabled pipeline leaves ordinary Search fully usable.
    private var checkedSession: FeatureSession?
    private var offered = false
    var supportsDiscovery: Bool {
        guard let session = data?.featureSession else { return false }
        return session.fullAccess && offered && session == checkedSession
    }

    func prepareDiscovery() async {
        guard let data, let session = data.featureSession, session.fullAccess, session != checkedSession else { return }
        do {
            let enabled = try await data.feature(discoveryCapabilities(), in: session, content: false) { answer in
                try decodeDiscoverySupport(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            checkedSession = session
            offered = enabled
        } catch ResponseError.NotFound {
            guard data.featureSession == session else { return }
            checkedSession = session
            offered = false
        } catch {
            // A later visit may probe again after a transport failure.
        }
    }

    var waitForPoll: @Sendable () async throws -> Void = { try await Task.sleep(for: .milliseconds(500)) }

    private struct Review {
        let id: UUID
        let session: FeatureSession
        let query: String
        let run: DiscoverRunHandle
    }
    @ObservationIgnored private var review: Review?

    func discover(_ text: String) async -> MediaSearchOutcome {
        await execute(text, change: nil)
    }

    func followUp(_ text: String, review: UUID, instruction: String) async -> MediaSearchOutcome {
        await execute(text, change: (review, instruction))
    }

    private func execute(_ text: String, change: (id: UUID, instruction: String)?) async -> MediaSearchOutcome {
        let query = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let data, let session = data.featureSession, supportsDiscovery else {
            return Self.failure(query, NativeRequestError.notReady)
        }
        do {
            let requestID = data.makeRequestID()
            let request: DiscoverRequestHandle
            if let change {
                guard let parent = review, parent.id == change.id, parent.session == session, parent.query == query else {
                    throw FeatureRequestError.Stale
                }
                request = try await data.feature(parent.run.review(), in: session, content: false) { answer in
                    try parent.run.followUp(requestId: requestID, instruction: change.instruction,
                                            status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                }
                guard review?.id == change.id else { throw FeatureRequestError.Stale }
            } else {
                request = try DiscoverRequestHandle(grant: session.grant, requestId: requestID, text: query)
            }
            try Task.checkCancellation()
            let run = try await data.feature(request.start(), in: session, content: false) { answer in
                try request.started(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            var terminal = false
            defer {
                if !terminal {
                    // A cancelled read may clean up just its acknowledged run.
                    // The new task never adopts the next ready session.
                    Task { @MainActor [weak data] in
                        guard let data, data.featureSession == session else { return }
                        _ = try? await data.feature(run.cancel(), in: session, content: false) { answer in
                            try run.cancelled(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                        }
                    }
                }
            }
            // A missed status response should not cancel a confirmed run.
            // Retry only the authorized GET, never the submission.
            var missedRead = false
            while true {
                try Task.checkCancellation()
                try await waitForPoll()
                let value: DiscoverPoll
                do {
                    value = try await data.feature(run.read(), in: session, content: false) { answer in
                        try run.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                    }
                    missedRead = false
                } catch {
                    guard !missedRead, !Task.isCancelled, data.featureSession == session else { throw error }
                    switch error {
                    case NativeRequestError.unreachable, NativeRequestError.closed,
                         ResponseError.ServerFailure, ResponseError.Preparing, ResponseError.Busy(nil):
                        missedRead = true
                        continue
                    default:
                        throw error
                    }
                }
                switch value {
                case .pending: continue
                case .cancelled, .failed:
                    terminal = true
                    return .failure(MediaSearchFailure(query: query, kind: .server,
                                                       message: "Discover did not finish. Run it again to retry.", retryable: true))
                case .ready(let page):
                    terminal = true
                    try Task.checkCancellation()
                    let next = page.canRefine ? Review(id: UUID(), session: session, query: query, run: run) : nil
                    let result = try page.outcome(reviewID: next?.id, lastChange: change?.instruction)
                    review = next
                    return result
                }
            }
        } catch {
            return Self.failure(query, error)
        }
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

private extension DiscoverPage {
    func outcome(reviewID: UUID?, lastChange: String?) throws -> MediaSearchOutcome {
        let rows: [MediaSearchRow] = try choices.map { choice in
            let card = choice.card
            guard let route = card.route.detailRoute else { throw ResponseError.Malformed }
            return .resolved(MediaSearchResult(kind: route.kind, media: route.media, title: card.title,
                                               subtitle: card.subtitle, poster: card.posterId.map {
                                                   BrowseImageKey(iid: $0, category: .poster)
                                               }, route: route, facts: choice.facts, interpretation: choice.interpretation))
        }
        let notes = MediaDiscoveryNotes(coverage: coverage, requirements: requirements, notices: notices,
                                        interpretation: interpretation, reviewID: reviewID, lastChange: lastChange)
        return .results(MediaSearchPage(query: query, rows: rows, discovery: notes))
    }
}
