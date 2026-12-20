import Foundation
import FerrexFoundation
import FerrexConnectFfi

enum ChannelCoverChoice {
    case automatic
    case library(BrowseImageKey, ChannelCrop)
    case photo(Data, ChannelCrop)
}

extension LiveFeatureData {
    func channelCovers(_ directory: ChannelDirectory) async throws -> ChannelCoversHandle? {
        let data = try current(directory.session)
        let client = directory.client
        return try await data.feature(client.coverCapabilities(), in: directory.session, content: false) { answer in
            try client.covers(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    func channelCover(_ card: ChannelCard, service: ChannelCoversHandle, in directory: ChannelDirectory) async throws -> ChannelCoverHandle {
        let data = try current(directory.session)
        guard !card.unavailable, directory.cards.contains(card) else { throw NativeRequestError.stale }
        return try await data.feature(service.read(channel: card.id), in: directory.session) { answer in
            try service.decode(channel: card.id, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    /// Original bytes stay on the device. A downsampled, re-encoded JPEG
    /// is staged only on Save. The subsequent command attaches that exact IID.
    func saveChannelCover(_ choice: ChannelCoverChoice, slot: ChannelCoverSlot, base: ChannelCoverHandle,
                          in session: FeatureSession) async throws -> ChannelCoverHandle {
        let data = try current(session)
        guard session.fullAccess else { throw FeatureRequestError.Unsupported }
        var stage: String?
        defer { if self.session == session { channelHome?.invalidate() } }
        do {
            let pick: ChannelCoverPick?
            let expected: String?
            switch choice {
            case .automatic:
                pick = nil
                expected = nil
            case .library(let key, let crop):
                pick = .image(iid: key.iid, crop: crop)
                expected = key.iid
            case .photo(let jpeg, let crop):
                let id = data.makeRequestID()
                let request = try base.upload(grant: session.grant, upload: id, length: UInt64(jpeg.count))
                var binary = try request.native(content: false)
                binary.body = .artwork(jpeg)
                stage = id
                let answer = ClientCoreAnswer(try await data.send(binary))
                try data.requireCurrent(session)
                expected = try base.checkUpload(upload: id, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
                pick = .photo(upload: id, crop: crop)
            }
            let command = try base.save(grant: session.grant, operation: data.makeRequestID(), slot: slot, choice: pick)
            let saved = try await data.feature(command, in: session, content: false) { answer in
                try base.saved(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
            }
            if let expected {
                guard saved.customized(slot: slot), saved.image(slot: slot)?.iid == expected else {
                    throw ChannelDeliveryError.changed
                }
            } else if saved.customized(slot: slot) {
                throw ChannelDeliveryError.changed
            }
            return saved
        } catch {
            // A stage is owner-specific. The server protects attachments
            // on an ambiguous save and expires any unclaimed upload.
            if let stage, (try? current(session)) != nil,
               let discard = try? base.discard(grant: session.grant, upload: stage).native(content: false) {
                _ = try? await data.send(discard)
            }
            throw error
        }
    }
}
