import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

extension LiveClientData {
    /// A cold detail is a single read. The projected file stays bound to the
    /// same movie and library as the route that admitted it.
    func resolvedMovie(_ item: ItemKey, in session: FeatureSession) async throws -> DetailMovie? {
        let key = try ContentId(item)
        guard key.kind == .movie else { throw FeatureRequestError.Invalid }
        let request = try ReferenceRequestHandle(grant: session.grant, requestId: makeRequestID(), items: [key])
        let record = try await feature(request.request(), in: session) { answer in
            try request.decodeMovie(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
        guard let record, record.route.matches(item) else { return nil }
        return record.detail
    }
}

private extension ResolvedMovie {
    var detail: DetailMovie {
        let file = DetailPlaybackFile(id: fileId, fileName: fileName, videoCodec: videoCodec, audioCodec: audioCodec,
                                      colorTransfer: colorTransfer, durationSeconds: durationSeconds)
        return DetailMovie(
            id: route.item.mediaId, library: route.libraryId, title: title,
            tagline: tagline, overview: overview, releaseDate: releaseDate,
            runtimeMinutes: runtimeMinutes.map(Int.init), contentRating: contentRating,
            voteAverage: voteAverage.map(Double.init), genres: genres, status: status, tmdbID: tmdbId,
            fileName: fileName, file: file, poster: poster.map { DetailImageRef(key: $0, role: .poster) },
            backdrop: backdrop.map { DetailImageRef(key: $0, role: .backdrop) },
            cast: cast.map(\.detail), crew: crew.map(\.detail), recommendations: recommendations.map(\.detail),
            similar: similar.map(\.detail))
    }
}

private extension ResolvedCredit {
    var detail: DetailCredit {
        DetailCredit(id: id, name: name, role: role, department: department,
                     profile: profile.map { DetailImageRef(key: $0, role: .profile) })
    }
}

private extension ResolvedRelated {
    var detail: DetailRelatedTitle { DetailRelatedTitle(tmdbID: tmdbId, title: title) }
}
