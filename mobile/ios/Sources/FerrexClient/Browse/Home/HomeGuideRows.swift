import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation

/// Home only supplies the normalized position. A separately checked channel
/// snapshot must still identify this exact session before we show the bar.
struct HomeGuideSlot: Hashable, Sendable {
    let channel: String
    let session: String
    let revision: UInt64
    let progress: Float?
    let poster: HomeChannelArtwork?
    let backdrop: HomeChannelArtwork?

    init(_ slot: HomeChannelPlacement) {
        channel = slot.channelId
        session = slot.sessionId
        revision = slot.sessionRevision
        progress = slot.hasPosition ? slot.progress : nil
        poster = slot.poster
        backdrop = slot.backdrop
    }

    static func image(_ image: HomeChannelArtwork, uploaded: BrowseImageKey.Category) -> BrowseImageKey? {
        guard image.width > 0, image.height > 0,
              Int(image.x) + Int(image.width) <= 10000, Int(image.y) + Int(image.height) <= 10000 else { return nil }
        let source: BrowseImageKey.Category
        switch image.category {
        case .poster: source = .poster
        case .backdrop: source = .backdrop
        case .thumbnail: source = .episode
        case .profile: return nil
        case nil: source = uploaded
        }
        return BrowseImageKey(iid: image.iid, category: source)
    }

    func progress(for fact: ChannelHomeFact) -> Float? {
        guard fact.channel == channel, fact.session == session, fact.revision == revision,
              fact.programme != nil,
              fact.phase == .paused || fact.phase == .playing, let progress, progress.isFinite else { return nil }
        return min(1, max(0, progress))
    }
}

struct HomeGuideDetail {
    let title: String
    let personal: Bool
    let fact: ChannelHomeFact?
    let programme: String?

    var subtitle: String? {
        if let programme { return programme }
        switch fact?.phase {
        case .waiting: return "Waiting for new episodes"
        case .exhausted: return "Lineup finished"
        case .needsAttention: return "Needs attention"
        default: return nil
        }
    }
}

/// One short-lived read owner per Home model. Coalesce demand from the
/// shelf and Continue Watching. Saved, hidden and off-screen IDs never
/// enter a summaries request.
@MainActor @Observable
final class HomeGuideRows {
    private(set) var visit = UUID()
    private(set) var details = [String: HomeGuideDetail]()
    private(set) var unavailable = Set<String>()
    @ObservationIgnored private var cells = [UUID: String]()
    @ObservationIgnored private var pending = Set<String>()
    @ObservationIgnored private var worker: Task<Void, Never>?
    @ObservationIgnored private var client: ChannelClientHandle?
    @ObservationIgnored private var binding: FeatureSession?
    @ObservationIgnored private var directory: [ChannelCard]?

    func reset() {
        visit = UUID()
        worker?.cancel()
        worker = nil
        cells.removeAll()
        pending.removeAll()
        unavailable.removeAll()
        details.removeAll()
        binding = nil
        directory = nil
        client = nil
    }

    func hide(_ cell: UUID) {
        guard let id = cells.removeValue(forKey: cell), !cells.values.contains(id) else { return }
        pending.remove(id)
    }

    func show(_ cell: UUID, channel: String, features: LiveFeatureData) {
        guard let session = features.session, session.fullAccess else { return }
        if let binding, binding != session { reset() }
        binding = session
        hide(cell)
        cells[cell] = channel
        guard details[channel] == nil, !unavailable.contains(channel) else { return }
        pending.insert(channel)
        guard worker == nil else { return }
        let token = visit
        worker = Task { @MainActor [weak self, weak features] in
            guard let self, let features else { return }
            defer { if token == visit { worker = nil } }
            do {
                try await Task.sleep(for: .milliseconds(40))
                guard token == visit, !pending.isEmpty, features.session == session else { return }
                let reader: ChannelClientHandle
                if let client { reader = client } else {
                    reader = try await features.guideClient(in: session)
                    guard token == visit, features.session == session, !Task.isCancelled else { return }
                    client = reader
                }
                while token == visit && !pending.isEmpty && !Task.isCancelled {
                    let ids = Array(pending.sorted().prefix(20))
                    pending.subtract(ids)
                    let cards: [String: HomeGuideDetail]
                    if reader.extras().summaries {
                        cards = try await features.visibleChannelSummaries(ids, client: reader, in: session)
                    } else {
                        if directory == nil {
                            let values = try await features.channelCards(reader, in: session)
                            guard token == visit, features.session == session, !Task.isCancelled else { return }
                            directory = values
                        }
                        let allowed = (directory ?? []).filter { !$0.archived && !$0.unavailable && ids.contains($0.id) }
                        cards = Dictionary(uniqueKeysWithValues: allowed.map { card in
                            (card.id, HomeGuideDetail(title: card.title, personal: card.kind == .personal, fact: nil, programme: nil))
                        })
                    }
                    guard token == visit, features.session == session, !Task.isCancelled else { return }
                    for id in ids where cells.values.contains(id) {
                        pending.remove(id)
                        if let current = cards[id] { details[id] = current }
                        else { unavailable.insert(id) }
                    }
                }
            } catch {
                // The next appearance or explicit Home refresh can retry.
                // Never replace a failed read with fabricated programme data.
                if token == visit { pending.removeAll() }
            }
        }
    }
}

extension LiveFeatureData {
    func visibleChannelSummaries(_ ids: [String], client: ChannelClientHandle, in session: FeatureSession) async throws
        -> [String: HomeGuideDetail] {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        let facts = try await data.feature(client.homeSummaries(channels: ids), in: session) { answer in
            try client.decodeHomeSummaries(channels: ids, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
        let routes = try await data.resolve(facts.compactMap(\.programme), in: session)
        try data.requireCurrent(session)
        return Dictionary(uniqueKeysWithValues: facts.map { fact in
            let resolved = fact.programme.flatMap { routes[$0]?.detailRoute } != nil
            return (fact.channel, HomeGuideDetail(title: fact.title, personal: fact.kind == .personal, fact: fact,
                                                  programme: resolved ? fact.programmeTitle : nil))
        })
    }
}
