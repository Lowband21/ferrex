import Foundation
import FerrexFoundation

/// How a failed sync may be retried (Android `RetryClassification`).
enum LibraryRetryClassification: Hashable, Sendable {
    case retryable, authRequired, notFound, notRetryable, invalidResponse
}

/// Why a library request produced nothing usable (Android `LibrarySyncFailure`).
enum LibrarySyncFailure: Error, Hashable, Sendable {
    case network(String)
    case http(code: Int, message: String)
    case parse(String)
    case emptyBody
    /// Larger than the endpoint's budget or the session's limit (an invalid
    /// response; Android reads an answer of any size). A series sync halves
    /// its chunk size, and leaves out a series too large on its own.
    case oversized(String)

    var message: String {
        switch self {
        case .network(let message), .http(_, let message), .parse(let message), .oversized(let message): message
        case .emptyBody: "Server returned an empty FlatBuffers response"
        }
    }

    var classification: LibraryRetryClassification {
        switch self {
        case .network: .retryable
        case .http(let code, _):
            switch code {
            case 401, 403: .authRequired
            case 404: .notFound
            case 408, 409, 425, 429, 500...599: .retryable
            default: .notRetryable
            }
        case .parse, .emptyBody, .oversized: .invalidResponse
        }
    }
}

typealias LibrarySyncResult<Value> = Result<Value, LibrarySyncFailure>

/// The five library requests (Android `LibrarySyncTransport`). Answers that do
/// not verify are failures; only cancellation throws.
@MainActor
protocol LibrarySyncTransport: AnyObject {
    /// `GET /api/v1/libraries`, as received (the repository verifies and caches it).
    func fetchLibraries() async throws -> LibrarySyncResult<Data>
    func syncMovieBatches(_ library: String, cachedVersions: [UInt32: UInt64]) async throws
        -> LibrarySyncResult<MovieBatchSyncPlan>
    /// One batch's `BatchFetchResponse`, as received (the cache verifies it before keeping it).
    func fetchMovieBatch(_ library: String, batchId: UInt32) async throws -> LibrarySyncResult<Data>
    func syncSeriesBundles(_ library: String, cachedVersions: [String: UInt64]) async throws
        -> LibrarySyncResult<SeriesBundleSyncPlan>
    /// One chunk's `SeriesBundleFetchResponse`, as received.
    func fetchSeriesBundles(_ library: String, seriesIds: [String]) async throws -> LibrarySyncResult<Data>
}

/// The library requests over the verified session's seam (`SessionModel.send`,
/// which is `NativeAuthorityOwner.send`): the owner attaches the route and the
/// bearer, refreshes once on a 401, re-verifies access on a 403 and drops any
/// answer from a session that ended or was replaced.
@MainActor
final class NativeLibrarySyncTransport: LibrarySyncTransport {
    typealias Send = @MainActor (NativeRequest) async throws -> NativeResponse

    private let send: Send

    init(send: @escaping Send) {
        self.send = send
    }

    func fetchLibraries() async throws -> LibrarySyncResult<Data> {
        try await exchange(.libraries(), body: nil)
    }

    func syncMovieBatches(_ library: String, cachedVersions: [UInt32: UInt64]) async throws
        -> LibrarySyncResult<MovieBatchSyncPlan> {
        try await exchange(.movieBatchesSync(library), body: LibraryWire.batchSyncRequest(cachedVersions)).flatMap { bytes in
            Self.decoded("Invalid movie sync response") { try LibraryWire.movieBatchSyncPlan(bytes, library: library) }
        }
    }

    func fetchMovieBatch(_ library: String, batchId: UInt32) async throws -> LibrarySyncResult<Data> {
        try await exchange(.movieBatchesFetch(library), body: LibraryWire.batchFetchRequest([batchId]))
    }

    func syncSeriesBundles(_ library: String, cachedVersions: [String: UInt64]) async throws
        -> LibrarySyncResult<SeriesBundleSyncPlan> {
        try await exchange(.seriesBundlesSync(library), body: LibraryWire.seriesBundleSyncRequest(cachedVersions))
            .flatMap { bytes in
                Self.decoded("Invalid series sync response") { try LibraryWire.seriesBundleSyncPlan(bytes, library: library) }
            }
    }

    func fetchSeriesBundles(_ library: String, seriesIds: [String]) async throws -> LibrarySyncResult<Data> {
        try await exchange(.seriesBundlesFetch(library), body: LibraryWire.seriesBundleFetchRequest(seriesIds))
    }

    private func exchange(_ endpoint: LibraryEndpoint, body: Data?) async throws -> LibrarySyncResult<Data> {
        let response: NativeResponse
        do {
            response = try await send(endpoint.request(body: body))
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as NativeRequestError {
            return .failure(Self.failure(error))
        } catch {
            return .failure(.network("Network unavailable"))
        }
        guard response.isSuccess else { return .failure(.http(code: response.status, message: "HTTP \(response.status)")) }
        guard !response.body.isEmpty else { return .failure(.emptyBody) }
        guard response.body.count <= endpoint.budget else {
            return .failure(.oversized(LibraryWireError.outsideBudget(bytes: response.body.count,
                                                                     budget: endpoint.budget).message))
        }
        return .success(response.body)
    }

    private static func decoded<Value>(_ fallback: String, _ decode: () throws -> Value) -> LibrarySyncResult<Value> {
        do { return .success(try decode()) }
        catch let error as LibraryWireError { return .failure(.parse(error.message)) }
        catch { return .failure(.parse(fallback)) }
    }

    /// What the seam's own failures mean to a sync. A session that is not ready
    /// or was replaced reads as an outage; the repository publishes nothing
    /// for a scope that is no longer bound.
    nonisolated static func failure(_ error: NativeRequestError) -> LibrarySyncFailure {
        switch error {
        case .notReady: .network("The session is not ready")
        case .stale: .network("The session changed")
        case .unreachable: .network("Network unavailable")
        case .invalidPath: .network("Invalid server URL")
        case .tooLarge: .oversized("The server's answer was larger than the session accepts")
        case .undecodable: .parse("Invalid library response")
        case .http(let status): .http(code: status, message: "HTTP \(status)")
        case .forbiddenHeader, .invalidHeader, .closed, .rejected, .unsupportedMessage: .network("Network unavailable")
        }
    }
}
