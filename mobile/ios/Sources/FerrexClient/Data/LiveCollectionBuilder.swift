import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation

/// Owns one verified parent for the current collection draft. Ordinary
/// library search has no access to this service.
@MainActor
@Observable
final class LiveCollectionBuilder: CollectionBuilding {
    private weak var data: LiveClientData?
    private(set) var progress: BuilderProgress?
    private(set) var missedStatus = false

    init(data: LiveClientData) {
        self.data = data
    }

    // Only probe on entering the builder. Recheck disabled servers on retry.
    private var checkedSession: FeatureSession?
    private var offered = false
    private(set) var availabilityMessage: String?
    var supportsDiscovery: Bool {
        guard let session = data?.featureSession else { return false }
        return session.fullAccess && offered && session == checkedSession
    }

    func prepareDiscovery() async {
        guard let data, let session = data.featureSession, session.fullAccess, !supportsDiscovery else { return }
        availabilityMessage = nil
        do {
            let enabled = try await data.feature(discoveryCapabilities(), in: session, content: false) { answer in
                try decodeDiscoverySupport(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            guard data.featureSession == session else { return }
            checkedSession = session
            offered = enabled
            if !enabled { availabilityMessage = "Collection building isn’t enabled on this server." }
        } catch ResponseError.NotFound {
            guard data.featureSession == session else { return }
            checkedSession = session
            offered = false
            availabilityMessage = "This server doesn’t support collection drafts."
        } catch {
            guard !Task.isCancelled, data.featureSession == session else { return }
            availabilityMessage = switch error {
            case ResponseError.Unauthorized, ResponseError.Forbidden:
                "This account can’t build collections."
            case ResponseError.ServerFailure, ResponseError.Preparing, ResponseError.Busy:
                "The server is busy. Try again in a moment."
            default:
                "Couldn’t check the server. Check your connection and try again."
            }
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

    func discover(_ text: String) async -> DraftOutcome {
        await execute(text, change: nil)
    }

    func followUp(_ text: String, review: UUID, instruction: String) async -> DraftOutcome {
        await execute(text, change: (review, instruction))
    }

    private func execute(_ text: String, change: (id: UUID, instruction: String)?) async -> DraftOutcome {
        let query = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let data, let session = data.featureSession, supportsDiscovery else {
            return Self.failure(NativeRequestError.notReady)
        }
        progress = nil
        missedStatus = false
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
            var proposalOnly = false
            var cursor: Int32?
            while true {
                try Task.checkCancellation()
                try await waitForPoll()
                let value: DiscoverPoll
                do {
                    if proposalOnly {
                        value = try await data.feature(run.read(), in: session, content: false) { answer in
                            try run.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                        }
                    } else {
                        let update = try await data.feature(run.review(), in: session, content: false) { answer in
                            try run.update(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                        }
                        try Task.checkCancellation()
                        if let sample = update.progress {
                            // The same sequence may add a new sampled clock or a cancellation.
                            if cursor.map({ sample.sequence >= $0 }) ?? true {
                                cursor = sample.sequence
                                progress = sample
                            }
                        } else {
                            progress = nil
                        }
                        value = update.result
                    }
                    try Task.checkCancellation()
                    missedRead = false
                    missedStatus = false
                } catch {
                    guard !missedRead, !Task.isCancelled, data.featureSession == session else { throw error }
                    switch error {
                    case ResponseError.NotFound(nil) where !proposalOnly && cursor == nil:
                        // Older servers can still finish a preview. No second start.
                        proposalOnly = true
                        continue
                    case NativeRequestError.unreachable, NativeRequestError.closed,
                         ResponseError.ServerFailure, ResponseError.Preparing, ResponseError.Busy(nil):
                        missedRead = true
                        missedStatus = true
                        continue
                    default:
                        throw error
                    }
                }
                switch value {
                case .pending: continue
                case .cancelled, .failed:
                    terminal = true
                    return .failure("The draft could not be completed. Try again or change your description.")
                case .ready(let page):
                    terminal = true
                    try Task.checkCancellation()
                    let next = proposalOnly ? nil : Review(id: UUID(), session: session, query: query, run: run)
                    let result = try page.outcome(reviewID: next?.id, lastChange: change?.instruction)
                    review = next
                    return result
                }
            }
        } catch {
            return Self.failure(error)
        }
    }

    func prepareSave(review id: UUID, title: String, picks: [BuilderPick]) async throws -> CollectionWrite {
        guard let data, let parent = review, parent.id == id, data.featureSession == parent.session,
              parent.session.fullAccess else { throw FeatureRequestError.Stale }
        let operation = data.makeRequestID()
        let command = try await data.feature(parent.run.review(), in: parent.session, content: false) { answer in
            try parent.run.prepareCollection(operationId: operation, title: title, picks: picks,
                                              status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
        try Task.checkCancellation()
        guard review?.id == id else { throw FeatureRequestError.Stale }
        return command
    }

    private static func failure(_ error: Error) -> DraftOutcome {
        let message: String = switch error {
        case ResponseError.Unauthorized, ResponseError.Forbidden:
            "Collection building is unavailable for this account."
        case ResponseError.Conflict, is FeatureRequestError:
            "This draft changed. Start a new draft with the same description."
        case ResponseError.Malformed, ResponseError.TooLarge:
            "The server returned an incomplete draft. Try again."
        case ResponseError.Busy, ResponseError.ServerFailure, ResponseError.Preparing:
            "The server is busy. Try building your draft again in a moment."
        default:
            "Couldn’t reach the server. Reconnect and try again."
        }
        return .failure(message)
    }
}

private extension DiscoverPage {
    func outcome(reviewID: UUID?, lastChange: String?) throws -> DraftOutcome {
        let picks = try choices.map { choice in
            let card = choice.card
            guard let route = card.route.detailRoute else { throw ResponseError.Malformed }
            return DraftPick(route: route, title: card.title, subtitle: card.subtitle,
                             poster: card.posterId.map { BrowseImageKey(iid: $0, category: .poster) },
                             facts: choice.facts, interpretation: choice.interpretation)
        }
        return .ready(CollectionDraft(query: query, picks: picks, coverage: coverage, requirements: requirements,
                                      notices: notices, interpretation: interpretation, reviewID: reviewID,
                                      lastChange: lastChange, canRefine: canRefine))
    }
}
