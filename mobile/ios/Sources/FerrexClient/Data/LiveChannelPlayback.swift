import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// Keep the verified mode, channel and device together. Even a successful
/// GET cannot return the handle used to control a native player.
@MainActor
protocol ChannelPlaybackPort: AnyObject {
    var retainedResume: Bool { get }
    func tune(_ action: ChannelTune) async throws -> ChannelPlaybackView
    func control(_ action: ChannelControl, sample: ChannelSample?) async throws -> ChannelPlaybackView
    func resolve(_ item: ContentId) async throws -> (DetailPlaybackSubject, String)
    func finished(uncertain: Bool)
}

@MainActor
final class LiveChannelPlayback: ChannelPlaybackPort {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let card: ChannelCard
    private var handle: ChannelPlaybackHandle?

    init(features: LiveFeatureData, directory: ChannelDirectory, card: ChannelCard) {
        self.features = features
        self.directory = directory
        self.card = card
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
        let data = try features.current(directory.session)
        guard let handle else { throw ChannelDeliveryError.changed }
        let command = try handle.control(operation: data.makeRequestID(), action: action, sample: sample)
        return try await post(command)
    }

    /// Never make a second write to learn whether an uncertain first one arrived.
    private func post(_ command: ChannelPlaybackCommandHandle) async throws -> ChannelPlaybackView {
        let session = directory.session
        let data = try features.current(session)
        let request = try command.request(grant: session.grant)
        handle = nil
        let receipt = try await data.feature(request, in: session, content: false) { answer in
            try command.decode(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
        try data.requireCurrent(session)
        handle = receipt
        return receipt.view()
    }

    func resolve(_ item: ContentId) async throws -> (DetailPlaybackSubject, String) {
        let session = directory.session
        let data = try features.current(session)
        let routes = try await data.resolve([item], in: session)
        guard let route = routes[item]?.detailRoute, try ContentId(route.item) == item else { throw ChannelDeliveryError.changed }
        let result = await LiveDetailRecords(data: data).record(for: route.item)
        try data.requireCurrent(session)
        guard let value = Self.subject(result, route: route) else { throw ChannelDeliveryError.changed }
        return value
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
        guard features.session == directory.session else { return }
        features.channelHome?.invalidate()
        features.channelGuide.uncertainPlayback = uncertain
        features.channelGuide.revision &+= 1
    }
}
