import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// Keep the verified mode, channel and device together. Even a successful
/// GET cannot return the handle used to control a native player.
@MainActor
protocol ChannelPlaybackPort: AnyObject {
    var rendererID: String? { get }
    var retainedResume: Bool { get }
    var lastInLineup: Bool { get }
    var lineupRevision: UInt64 { get }
    func playerOrder() async throws -> PlayerChannelOrder
    func tune(_ action: ChannelTune) async throws -> ChannelPlaybackView
    func control(_ action: ChannelControl, sample: ChannelSample?) async throws -> ChannelPlaybackView
    /// The last command once more, exactly as it was, after nobody has answered it. The server carries it out once.
    func again() async throws -> ChannelPlaybackView
    func resolve(_ item: ContentId) async throws -> (DetailPlaybackSubject, String)
    func finished(uncertain: Bool)
}

extension ChannelPlaybackPort {
    var rendererID: String? { nil }
}

@MainActor
final class LiveChannelPlayback: ChannelPlaybackPort {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let card: ChannelCard
    private let skip: ChannelGuideSkipHandle?
    /// The directory's, or what the same account has in its place after an outage.
    private var session: FeatureSession
    private var handle: ChannelPlaybackHandle?
    /// Sent, and not answered. Whether it arrived is not known, so no other command may follow it.
    private var unanswered: ChannelPlaybackCommandHandle?
    private(set) var rendererID: String?
    // Progress checkpoints leave a visible list in place. A withdrawal,
    // changed preview or replay target must replace that exact presentation.
    private(set) var lineupRevision: UInt64 = 0
    private var order: ChannelPlaybackLineup? {
        didSet { if order != oldValue { lineupRevision &+= 1 } }
    }
    private var deadline: ContinuousClock.Instant?

    var lastInLineup: Bool {
        guard let order else { return false }
        return Int(order.cursor) + 1 == order.entries.count
    }

    func playerOrder() async throws -> PlayerChannelOrder {
        guard let order else { throw ChannelDeliveryError.changed }
        _ = try current()
        let result = try await features.playerOrder(order, in: session, deadline: deadline)
        guard self.order == order else { throw ChannelDeliveryError.changed }
        return result
    }

    init(features: LiveFeatureData, directory: ChannelDirectory, card: ChannelCard, skip: ChannelGuideSkipHandle? = nil) {
        self.features = features
        self.directory = directory
        self.card = card
        self.skip = skip
        session = directory.session
    }

    /// The guide reads everything again after an outage. What plays goes on with what it has, and the server still
    /// refuses a command if the channel was changed from elsewhere in the meantime.
    private func current() throws -> LiveClientData {
        if features.session != session, survives {
            guard let next = features.session else { throw ChannelDeliveryError.away }
            if next.scope == session.scope, next.fullAccess == session.fullAccess { session = next }
        }
        return try features.current(session)
    }

    /// Still signed in, with the same libraries.
    private var survives: Bool { features.data?.readBinding?.scope == session.scope }

    /// Nobody answered. An answer is dropped as well once the session is lost.
    private func isAway(_ error: any Error) -> Bool {
        guard survives else { return false }
        return switch error {
        case ChannelDeliveryError.away, NativeRequestError.unreachable, NativeRequestError.notReady: true
        case NativeRequestError.stale: features.session != session
        default: false
        }
    }

    var retainedResume: Bool { directory.client.support().retainedResume }

    private func destination() throws -> (LiveClientData, String, ChannelModeView) {
        let data = try features.current(directory.session)
        guard directory.session.fullAccess, directory.cards.contains(card), !card.unavailable, !card.archived,
              let device = data.verifiedIdentity?.deviceID.uuidString.lowercased(), let mode = directory.mode else {
            throw ChannelDeliveryError.changed
        }
        return (data, device, mode)
    }

    func tune(_ action: ChannelTune) async throws -> ChannelPlaybackView {
        let (data, device, mode) = try destination()
        if let skip {
            let command = try skip.prepare(grant: directory.session.grant, operation: data.makeRequestID(), device: device,
                                           card: card, mode: mode, action: action)
            return try await post(command)
        }
        let command = try directory.client.tune(operation: data.makeRequestID(), device: device, card: card, mode: mode, action: action)
        return try await post(command)
    }

    func apply(_ order: [String], to programme: ChannelSessionProgramme) async throws {
        let (data, device, mode) = try destination()
        let command = try directory.client.editUpcoming(operation: data.makeRequestID(), device: device, card: card,
                                                        mode: mode, programme: programme, order: order)
        defer { if features.session == directory.session { features.channelHome?.invalidate() } }
        _ = try await post(command)
    }

    func control(_ action: ChannelControl, sample: ChannelSample?) async throws -> ChannelPlaybackView {
        guard let data = features.data, let handle else { throw ChannelDeliveryError.changed }
        let command = try handle.control(operation: data.makeRequestID(), action: action, sample: sample)
        return try await post(command)
    }

    func again() async throws -> ChannelPlaybackView {
        guard let unanswered else { throw ChannelDeliveryError.changed }
        return try await post(unanswered)
    }

    /// Never make a second write to learn whether an uncertain first one arrived. Only the same one may follow it.
    private func post(_ command: ChannelPlaybackCommandHandle) async throws -> ChannelPlaybackView {
        handle = nil
        unanswered = command
        let start: ContinuousClock.Instant
        let receipt: ChannelPlaybackHandle
        do {
            let data = try current()
            let session = self.session
            let request = try command.request(grant: session.grant)
            start = .now
            receipt = try await data.feature(request, in: session, content: false) { answer in
                try command.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            try data.requireCurrent(session)
        } catch {
            if isAway(error) { throw ChannelDeliveryError.away }
            unanswered = nil
            throw error
        }
        unanswered = nil
        handle = receipt
        // A ticketless pause retains the installed decoder. A resumed
        // decoder may keep its native launch but receives a fresh directive.
        if let id = receipt.rendererId() { rendererID = id }
        // A missing presentation must never turn a confirmed write into a retry.
        order = try? receipt.lineup(grant: session.grant)
        deadline = order?.forecast.map { start.advanced(by: .milliseconds(min($0.refreshAfterMs, 86_400_000))) }
        return receipt.view()
    }

    func resolve(_ item: ContentId) async throws -> (DetailPlaybackSubject, String) {
        do {
            let data = try current()
            let session = self.session
            let routes = try await data.resolve([item], in: session)
            guard let route = routes[item]?.detailRoute, try ContentId(route.item) == item else { throw ChannelDeliveryError.changed }
            let result = await LiveDetailRecords(data: data).record(for: route.item)
            try data.requireCurrent(session)
            if let value = Self.subject(result, route: route) { return value }
            // Details that could not be read do not say why. A server that is there finds the title once more.
            if case .failed = result { _ = try await data.resolve([item], in: session) }
            throw ChannelDeliveryError.changed
        } catch let error where isAway(error) {
            throw ChannelDeliveryError.away
        }
    }

    static func subject(_ result: DetailRecordLoad, route: BrowseDetailRoute) -> (DetailPlaybackSubject, String)? {
        guard case .loaded(let record, _) = result else { return nil }
        let subject: DetailPlaybackSubject
        let title: String
        switch record {
        case .movie(let movie) where route.kind == .movie:
            guard let file = movie.file else { return nil }
            subject = DetailPlaybackSubject(media: movie.id, kind: .movie, library: movie.library, file: file)
            title = movie.title
        case .episode(let episode, let series, _) where route.kind == .episode:
            guard let file = episode.file, DetailKey.canonical(episode.series) == route.series?.value else { return nil }
            subject = DetailPlaybackSubject(media: episode.id, kind: .episode, library: episode.library, file: file)
            let number = String(format: "S%02u E%02u", episode.seasonNumber, episode.episodeNumber)
            title = [series?.title, number, episode.title].compactMap { $0 }.joined(separator: " · ")
        default: return nil
        }
        guard DetailKey.canonical(subject.media) == route.media.value,
              let library = subject.library, DetailKey.canonical(library) == route.library.value,
              UUID(uuidString: subject.file.id) != nil else { return nil }
        return (subject, title)
    }

    func finished(uncertain: Bool) {
        handle = nil
        unanswered = nil
        order = nil
        deadline = nil
        guard features.session?.scope == session.scope else { return }
        features.channelHome?.invalidate()
        features.channelGuide.uncertainPlayback = uncertain
        features.channelGuide.revision &+= 1
    }
}
