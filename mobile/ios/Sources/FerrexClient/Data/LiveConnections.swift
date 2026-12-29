import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// The server returns a complete navigation request with every choice.
/// Only an explicit Follow or Unfollow action uses the write endpoint.
enum MediaConnections {
    struct Node: Codable, Equatable, Sendable {
        var work: [String: BrowseID]?
        var person: Int64?
        var collection: BrowseID?

        static func origin(_ route: ShellRoute) -> Self? {
            switch route {
            case .collections(let collection?):
                return Self(collection: collection)
            case .detail(let item):
                guard item.shellKeysAreValid else { return nil }
                let media: String? = item.kind == .season ? item.series : item.media
                guard let media, let id = BrowseID(media) else { return nil }
                let kind = switch item.kind {
                case .movie: "Movie"
                case .series, .season: "Series"
                case .episode: "Episode"
                }
                return Self(work: [kind: id])
            default:
                return nil
            }
        }
    }

    struct Filters: Codable, Equatable, Sendable {
        var maxMinutes: Int?
        var hideWatched: Bool?
        var outsideGenres: Bool?
        var otherDirectors: Bool?
        var otherFranchises: Bool?
        var without: String?
        var firstRole: String?
        var secondRole: String?
    }

    struct Grant: Codable, Equatable, Sendable {
        let accountId: String
        let serverId: String
        let policyRevision: Int64
        let corpusRevision: Int64

        init(_ scope: ContentGrant) {
            accountId = scope.accountID
            serverId = scope.serverID
            policyRevision = scope.policyRevision
            corpusRevision = scope.corpusRevision
        }
    }

    struct Query: Codable, Equatable, Sendable {
        var expected: Grant?
        var source: Node
        var other: Node?
        var view: String?
        var filters: Filters?
        var topic: String?
        var omit: [Node]?
        var text: String?
        var page: Int?

        func searching(_ text: String) -> Self {
            var next = self
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            next.text = String(String.UnicodeScalarView(trimmed.unicodeScalars.prefix(96)))
            next.page = 0
            return next
        }
    }

    struct Interest: Codable, Equatable, Sendable {
        let topic: String
        let follow: Bool
        let expected: Grant
    }

    struct Action: Decodable, Sendable {
        let label: String
        let request: Query
    }

    struct Link: Decodable, Sendable {
        let mediaId: [String: BrowseID]
        let libraryId: BrowseID
        let seriesId: BrowseID?
        let seasonId: BrowseID?
        let posterIid: BrowseID?

        var route: BrowseDetailRoute? {
            guard mediaId.count == 1, let (kind, id) = mediaId.first else { return nil }
            switch kind {
            case "Movie": return BrowseDetailRoute(kind: .movie, media: id, library: libraryId)
            case "Series": return BrowseDetailRoute(kind: .series, media: id, library: libraryId)
            case "Episode":
                guard let seriesId, seasonId != nil else { return nil }
                return BrowseDetailRoute(kind: .episode, media: id, series: seriesId, library: libraryId)
            default: return nil
            }
        }

        var poster: BrowseImageKey? {
            posterIid.map { BrowseImageKey(iid: $0.value, category: route?.kind == .episode ? .episode : .poster) }
        }
    }

    struct Fact: Decodable, Sendable {
        let label: String
        let value: String
    }

    struct Evidence: Decodable, Sendable {
        let scope: String
        let facts: [Fact]
    }

    struct Card: Decodable, Sendable {
        let title: String
        let subtitle: String
        let reasons: [String]
        let open: Link?
        let actions: [Action]
        var evidence: [Evidence]? = nil
    }

    struct Group: Decodable, Sendable {
        let kind: String
        let title: String
        let detail: String
        let items: [Card]
        let actions: [Action]
        let interest: Interest?
        var shared: [Evidence]? = nil
    }

    struct Coverage: Decodable, Sendable {
        let movies, moviesWithCredits, episodes, episodesWithCredits, episodesWithGuests, series, seriesWithCredits: Int
    }

    struct Profile: Decodable, Sendable {
        let id: Int64
        let titleCount: Int
        let department: String?
        let birthplace: String?
        let born: String?
        let died: String?
        let age: Int?
        let biography: String?
        let about: Query?

        var count: String {
            titleCount == 1 ? "1 title in your library" : "\(titleCount) titles in your library"
        }

        var summary: String {
            let years = age.map { died == nil ? "Age \($0)" : "Died aged \($0)" }
            if years == nil, let birthplace { return "Born in \(birthplace)" }
            let facts = [years, birthplace].compactMap { $0 }
            return (facts.isEmpty ? [department, count].compactMap { $0 } : facts)
                .joined(separator: " · ")
        }

        /// Never attach another person's dates or request to this portrait.
        func belongs(to query: Query) -> Bool {
            let person = Node(person: id)
            guard id > 0, query.source == person, query.other == nil, titleCount >= 0 else { return false }
            if query.view == "profile" { return about == nil }
            return about?.source == person && about?.view == "profile" && about?.other == nil
        }
    }

    /// Always addressed by the signed-in library. Provider-only suggestions
    /// carry no reason to follow.
    struct Related: Decodable, Sendable {
        let title: String
        let subtitle: String
        let open: Link
        let reason: Action?
    }

    struct Page: Decodable, Sendable {
        let title: String
        let detail: String
        let actions: [Action]
        let groups: [Group]
        let searchHint: String?
        let notice: String?
        let coverage: Coverage
        let authority: Grant
        var profile: Profile? = nil
        var related: [Related]? = nil
    }

    struct Envelope<Value: Decodable & Sendable>: Decodable, Sendable {
        let status: String
        let data: Value
    }

    /// A route may occur under multiple reasons on the same page.
    struct Place: Hashable {
        let group: Int
        let item: Int
        let route: BrowseDetailRoute?
    }

    /// Frame memory holds choices only. Every return reads the page again.
    @MainActor
    @Observable
    final class Trail: Identifiable {
        nonisolated let id = UUID()
        let origin: Node
        private(set) var query: Query
        private(set) var visit = UUID()
        private var previous: [(query: Query, place: Place?, cover: BrowseImageKey?, backdrop: BrowseImageKey?)] = []
        private(set) var backdrop: BrowseImageKey?
        private(set) var cover: BrowseImageKey?
        private(set) var returning = false
        var place: Place?
        var selection: BrowseDetailRoute?

        init(origin: Node, cover: BrowseImageKey? = nil, backdrop: BrowseImageKey? = nil, reason: Query? = nil) {
            self.origin = origin
            self.cover = origin.work == nil ? nil : cover
            self.backdrop = origin.work == nil ? nil : backdrop
            query = reason ?? Query(source: origin)
        }

        func read(_ next: Query, from source: Place? = nil, card: Link? = nil) {
            selection = nil
            returning = false
            place = nil
            if next != query {
                if previous.count >= 48 { previous.removeFirst() }
                previous.append((query, source, cover, backdrop))
                // Retain only the artwork key tied to this exact work. The
                // new read supplies all titles, actions and evidence.
                if next.source != query.source {
                    backdrop = nil
                    cover = nil
                    if let card, card.route != nil, next.source.work == card.mediaId {
                        cover = card.poster
                    }
                }
                query = next
            }
            visit = UUID()
        }

        func back() -> Bool {
            guard let prior = previous.popLast() else { return false }
            selection = nil
            query = prior.query
            place = prior.place
            cover = prior.cover
            backdrop = prior.backdrop
            returning = true
            visit = UUID()
            return true
        }
    }
}

extension LiveFeatureData {
    private func connectionRequest<Input: Encodable, Output: Decodable & Sendable>(
        _ input: Input, writing: Bool, session: FeatureSession, related: Bool = false
    ) async throws -> Output {
        if writing && !session.fullAccess { throw FeatureRequestError.Unsupported }
        let data = try current(session)
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        let path = writing ? "/api/v1/discovery/interests" : "/api/v1/discovery/connections"
        let request = FeatureRequest(method: .post, readOnly: !writing, path: path,
                                     query: related ? [FeatureParameter(name: "related", value: "true")] : [],
                                     body: try encoder.encode(input), maximumBytes: 1_048_576)
        return try await data.feature(request, in: session) { answer in
            guard answer.status == 200 else { throw NativeRequestError.notReady }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            let value = try decoder.decode(MediaConnections.Envelope<Output>.self, from: answer.body)
            guard value.status == "success" else { throw ResponseError.Malformed }
            return value.data
        }
    }

    func connections(_ query: MediaConnections.Query, in session: FeatureSession,
                     related: Bool = false) async throws -> MediaConnections.Page {
        let grant = MediaConnections.Grant(session.scope.grant)
        var input = query
        input.expected = grant
        var page: MediaConnections.Page = try await connectionRequest(input, writing: false, session: session, related: related)
        guard page.authority == grant else { throw NativeRequestError.stale }
        if related {
            for card in page.related ?? [] {
                guard let route = card.open.route, route.kind == .movie || route.kind == .series,
                      route.item.shellKeysAreValid, session.scope.permits(route.library.value) else {
                    throw ResponseError.Malformed
                }
            }
        } else {
            page.related = nil
        }
        if let person = page.profile, !person.belongs(to: input) { throw ResponseError.Malformed }
        if input.view == "profile" && page.profile == nil { throw ResponseError.Malformed }
        for group in page.groups {
            if let change = group.interest, change.expected != grant { throw NativeRequestError.stale }
            for card in group.items {
                if let open = card.open {
                    guard let route = open.route, route.item.shellKeysAreValid,
                          session.scope.permits(route.library.value) else { throw ResponseError.Malformed }
                }
            }
        }
        return page
    }

    func connectionInterest(_ change: MediaConnections.Interest, in session: FeatureSession) async throws {
        guard change.expected == MediaConnections.Grant(session.scope.grant) else { throw NativeRequestError.stale }
        let saved: MediaConnections.Interest = try await connectionRequest(change, writing: true, session: session)
        guard change == saved else { throw ResponseError.Malformed }
    }
}
