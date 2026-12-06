import Foundation
import FerrexFoundation
import FerrexConnectFfi

// JSON reads decoded by ferrex-client-core (exported through FerrexConnectFfi).
// The session's seam sends the request and returns every status; the decoder
// gets the status, the `Retry-After` header as received and the whole body,
// and refuses with a typed `ResponseError` that never carries server prose.

/// The session's authorized request seam (`SessionModel.send`).
typealias ClientRequestSend = @MainActor (NativeRequest) async throws -> NativeResponse

/// One answer as client-core's decoders take it.
struct ClientCoreAnswer: Sendable, Equatable {
    let status: UInt16
    /// The `Retry-After` header as received, or nil.
    let retryAfter: String?
    let body: Data

    init(status: UInt16, retryAfter: String?, body: Data) {
        self.status = status
        self.retryAfter = retryAfter
        self.body = body
    }

    init(_ response: NativeResponse) {
        self.init(status: UInt16(clamping: response.status), retryAfter: response.header("Retry-After"),
                  body: response.body)
    }
}

/// Why a client-core read produced nothing usable.
enum ClientCoreReadFailure: Error, Sendable {
    /// The seam sent nothing, or no answer arrived.
    case transport(NativeRequestError)
    /// The decoder refused the answer.
    case response(ResponseError)
    /// The answer decoded but names another server, account or grant than
    /// the session's, or another request than the one sent.
    case mismatch
}

enum ClientCoreReads {
    /// Sends `request` through the seam. Every status comes back as an
    /// answer; only cancellation throws.
    @MainActor
    static func exchange(_ send: ClientRequestSend, _ request: NativeRequest) async throws
        -> Result<ClientCoreAnswer, ClientCoreReadFailure> {
        do {
            let response = try await send(request)
            return .success(ClientCoreAnswer(response))
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as NativeRequestError {
            return .failure(.transport(error))
        } catch {
            return .failure(.transport(.unreachable))
        }
    }

    /// A GET of a decoder's path, such as `HomeRead.path`, which may carry a
    /// query: the seam takes path segments and query items apart. Nil when
    /// the path is not a server path.
    static func get(_ path: String, evidence: NativeRequest.Evidence) -> NativeRequest? {
        guard let components = URLComponents(string: path), components.host == nil, components.scheme == nil,
              components.fragment == nil else { return nil }
        let segments = components.path.split(separator: "/", omittingEmptySubsequences: true).joined(separator: "/")
        guard !segments.isEmpty else { return nil }
        let query = (components.queryItems ?? []).map { NativeRequest.QueryItem($0.name, $0.value) }
        return NativeRequest(.get, path: segments, query: query, accept: .json, evidence: evidence)
    }

    /// A POST of a JSON body to a request's path, such as
    /// `CatalogIndexRequest.path()`, which starts with a slash. Nil when the
    /// path is not a server path or carries a query.
    static func post(_ path: String, json body: Data, evidence: NativeRequest.Evidence) -> NativeRequest? {
        guard var request = get(path, evidence: evidence), request.query.isEmpty else { return nil }
        request.method = .post
        request.body = .json(body)
        return request
    }

    /// Runs a client-core decode; its refusal becomes a read failure.
    static func decoding<Value>(_ decode: () throws -> Value) -> Result<Value, ClientCoreReadFailure> {
        do {
            return .success(try decode())
        } catch let error as ResponseError {
            return .failure(.response(error))
        } catch {
            return .failure(.response(.Malformed))
        }
    }

    /// The canonical lowercase spelling of a UUID, or the text itself when it
    /// is none (so it can only equal the same text).
    static func canonical(_ text: String) -> String {
        LibraryIdentity.canonical(text) ?? text
    }
}

extension ClientCoreReadFailure {
    /// What the screen says. It never repeats the server's words: a
    /// `ResponseError` carries only its status, reason token and wait.
    var message: String {
        switch self {
        case .transport(let error):
            switch error {
            case .notReady, .stale: "The session changed. Retry."
            case .unreachable: "The server could not be reached. Retry."
            case .tooLarge: "The server's answer was larger than this app reads."
            case .undecodable: "The server's answer could not be read."
            case .http(let status): "The server refused the request (HTTP \(status))."
            case .invalidPath, .forbiddenHeader, .invalidHeader, .closed, .rejected, .unsupportedMessage:
                "The request could not be sent."
            }
        case .response(let error):
            switch error {
            case .Preparing: "The server is still preparing this. Retry in a moment."
            case .Unauthorized: "Sign in again to continue."
            case .Forbidden: "This account may not read this."
            case .NotFound: "The server does not have this."
            case .Conflict: "The server's state changed while it answered. Retry."
            case .Busy(let seconds):
                seconds.map { "The server is busy. Retry in \($0) seconds." } ?? "The server is busy. Retry shortly."
            case .Rejected(let status, _): "The server refused the request (HTTP \(status))."
            case .ServerFailure(let status): "The server failed (HTTP \(status)). Retry."
            case .TooLarge: "The server's answer was larger than this app reads."
            case .Malformed: "The server's answer could not be read."
            }
        case .mismatch:
            "The answer belongs to another server, account or access grant. Retry."
        }
    }
}
