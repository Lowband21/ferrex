import Foundation
import FerrexFoundation

/// The two artwork requests (Android `ImageManifestTransport` and the image
/// loader's blob call). Answers that do not pass their checks are failures;
/// only cancellation throws.
@MainActor
protocol ArtworkTransport: AnyObject {
    /// `POST /api/v1/images/manifest` for at most `ArtworkWire.batchLimit` keys.
    func manifest(_ keys: [ArtworkKey]) async throws -> Result<[ArtworkKey: ArtworkManifestStatus], ArtworkFailure>
    /// `GET /api/v1/images/blob/{token}`, refused above `budget` bytes.
    func blob(_ token: String, budget: Int) async throws -> Result<ArtworkBlob, ArtworkFailure>
}

/// The artwork requests over the verified session's seam (`SessionModel.send`):
/// the owner attaches the route and the bearer, refreshes once on a 401 and
/// drops any answer from a session that ended or was replaced.
///
/// - Neither request counts as reachability evidence (`NativeRequest.Evidence`:
///   artwork failures say nothing about the server); a 403 is an access refusal,
///   since both read content the grant controls.
/// - A blob must answer 200 within its budget (by `Content-Length` and by the
///   bytes received), carry exactly the bytes its unencoded `Content-Length`
///   declares (ImageIO decodes some truncated images partially), declare an
///   image type the server sends, and start with that type's magic bytes. The
///   seam refuses an answer over 32 MiB before downloading it; the category's
///   budget is checked once the answer has arrived, since `NativeRequest`
///   carries no per-request limit.
@MainActor
final class NativeArtworkTransport: ArtworkTransport {
    typealias Send = @MainActor (NativeRequest) async throws -> NativeResponse

    private let send: Send
    private let manifestBudget: Int

    init(send: @escaping Send, manifestBudget: Int = ArtworkBudget.standard.manifestBytes) {
        self.send = send
        self.manifestBudget = manifestBudget
    }

    func manifest(_ keys: [ArtworkKey]) async throws -> Result<[ArtworkKey: ArtworkManifestStatus], ArtworkFailure> {
        guard !keys.isEmpty else { return .success([:]) }
        let request = NativeRequest(.post, path: ArtworkWire.manifestPath,
                                    body: .flatBuffers(ArtworkWire.manifestRequest(keys)), accept: .flatBuffers,
                                    evidence: [.accessRefusal])
        let response: NativeResponse
        switch try await exchange(request) {
        case .success(let answer): response = answer
        case .failure(let failure): return .failure(failure)
        }
        guard response.isSuccess else { return .failure(.http(status: response.status)) }
        do {
            return .success(try ArtworkWire.manifest(response.body, requested: keys, budget: manifestBudget))
        } catch let failure as ArtworkFailure {
            return .failure(failure)
        } catch {
            return .failure(.invalid("Invalid image manifest"))
        }
    }

    func blob(_ token: String, budget: Int) async throws -> Result<ArtworkBlob, ArtworkFailure> {
        guard ArtworkToken.isValid(token) else { return .failure(.invalid("Invalid image token")) }
        let request = NativeRequest(.get, path: ArtworkWire.blobPath(token), accept: .mediaType("image/*"),
                                    evidence: [.accessRefusal])
        let response: NativeResponse
        switch try await exchange(request) {
        case .success(let answer): response = answer
        case .failure(let failure): return .failure(failure)
        }
        if response.status == 404 { return .failure(.missing("Image not found")) }
        guard response.status == 200 else { return .failure(.http(status: response.status)) }
        let declared = response.header("content-length").flatMap { Int($0.trimmingCharacters(in: .whitespaces)) }
        if let declared, declared > budget { return .failure(.oversized(bytes: declared, budget: budget)) }
        guard response.body.count <= budget else { return .failure(.oversized(bytes: response.body.count, budget: budget)) }
        guard !response.body.isEmpty else { return .failure(.invalid("Image is empty")) }
        // An encoded answer's length counts the encoded bytes; only an
        // unencoded one can be compared with what arrived.
        let encoding = response.header("content-encoding")?.trimmingCharacters(in: .whitespaces).lowercased() ?? "identity"
        if let declared, encoding == "identity", declared != response.body.count {
            return .failure(.invalid("Image answer is incomplete"))
        }
        let contentType = response.header("content-type") ?? ""
        guard let format = ArtworkFormat(mediaType: contentType) else {
            return .failure(.unsupportedType(contentType.isEmpty ? "(none)" : contentType))
        }
        guard let actual = ArtworkFormat.sniff(response.body), actual == format else {
            return .failure(.typeMismatch(declared: format.mediaType,
                                          actual: ArtworkFormat.sniff(response.body)?.mediaType ?? "unrecognized bytes"))
        }
        return .success(ArtworkBlob(bytes: response.body, format: format))
    }

    private func exchange(_ request: NativeRequest) async throws -> Result<NativeResponse, ArtworkFailure> {
        do {
            return .success(try await send(request))
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as NativeRequestError {
            try Task.checkCancellation()
            return .failure(Self.failure(error))
        } catch {
            try Task.checkCancellation()
            return .failure(.unavailable("Network unavailable"))
        }
    }

    /// What the seam's own failures mean for artwork.
    nonisolated static func failure(_ error: NativeRequestError) -> ArtworkFailure {
        switch error {
        case .notReady: .unavailable("The session is not ready")
        case .stale: .unavailable("The session changed")
        case .unreachable: .unavailable("Network unavailable")
        case .tooLarge: .invalid("The server's answer was larger than the session accepts")
        case .undecodable: .invalid("Invalid image response")
        case .http(let status): .http(status: status)
        case .invalidPath, .forbiddenHeader, .invalidHeader, .closed, .rejected, .unsupportedMessage:
            .unavailable("Network unavailable")
        }
    }
}
