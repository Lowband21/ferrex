import Foundation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// One movie's or episode's own watch progress, `GET api/v1/media/{id}/progress`
/// for its logical id, decoded by ferrex-client-core's `decodeMediaProgress`:
/// the read Android's resume (`WatchStatePlaybackResumeProgressProvider`) and
/// detail pages both make. Detail watch state reads it for labels; Play reads
/// it again, fresh, for where to start.
enum MediaProgressRead {
    static func path(_ media: MediaKey) -> String { "api/v1/media/\(media)/progress" }

    /// The item's progress through the session's seam; nil when it has
    /// neither progress nor a completion. Every answer comes back as a result
    /// (a refusal, no answer, an answer for another item); only cancellation throws.
    @MainActor
    static func read(_ media: MediaKey, send: ClientRequestSend) async throws -> Result<DetailProgress?, ClientCoreReadFailure> {
        let request = NativeRequest(.get, path: path(media), accept: .json, evidence: [.reachability, .accessRefusal])
        return try await ClientCoreReads.exchange(send, request).flatMap { answer in
            ClientCoreReads.decoding {
                try decodeMediaProgress(requestedMediaId: media, status: answer.status, retryAfter: answer.retryAfter,
                                        body: answer.body)
            }
        }.map { progress in
            progress.map {
                DetailProgress(positionSeconds: Double($0.positionSeconds), durationSeconds: Double($0.durationSeconds),
                               completed: $0.isCompleted)
            }
        }
    }
}
