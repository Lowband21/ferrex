import Foundation

/// One request a product client sends through the verified session's route.
///
/// The route (an HTTPS server or the direct bridge's loopback capability) and
/// the account credential never appear here: the owner resolves `path` against
/// the current route and attaches the current bearer itself. Values are plain
/// data, so data layers can build them anywhere and fakes can compare them.
public struct NativeRequest: Sendable, Equatable {
    public enum Method: String, Sendable, Equatable {
        case get = "GET", post = "POST", put = "PUT", patch = "PATCH", delete = "DELETE", head = "HEAD"
    }

    /// A request body. The seam sets the matching `Content-Type`.
    public enum Body: Sendable, Equatable {
        case json(Data)
        case flatBuffers(Data)
        /// A bounded artwork upload. Never encoded as JSON or replayed.
        case artwork(Data)
    }

    /// The representation asked for with `Accept`.
    public enum Format: Sendable, Equatable {
        case json
        case flatBuffers
        /// Another media type, such as `image/*`. Must be a single header-safe value.
        case mediaType(String)
    }

    public struct QueryItem: Sendable, Equatable {
        public var name: String
        public var value: String?
        public init(_ name: String, _ value: String?) {
            self.name = name
            self.value = value
        }
    }

    /// What an unanswered or refused request tells the shared connection
    /// lifecycle, matching Android's `NoReachabilityEvidence` and `answered()`.
    public struct Evidence: OptionSet, Sendable, Hashable {
        public let rawValue: UInt8
        public init(rawValue: UInt8) { self.rawValue = rawValue }
        /// No answer at all counts against the server's reachability. Leave it
        /// out for artwork and streams, whose failures say nothing about the server.
        public static let reachability = Evidence(rawValue: 1 << 0)
        /// A 403 means content access may have changed, so access is verified
        /// again at once. Use it for content reads, not for admin-only routes.
        public static let accessRefusal = Evidence(rawValue: 1 << 1)
        /// A write may change this account's policy or library set. Ask
        /// the lifecycle for fresh access on acceptance or unknown delivery.
        public static let accessMutation = Evidence(rawValue: 1 << 2)
    }

    /// Reads can be replayed after a 401 and one successful rotation.
    /// A write with its own recovery semantics can request a single send.
    public var replayAfterRefresh = true

    public var method: Method
    /// A server path such as `api/v1/media/query`. Only path segments: no
    /// scheme, host, query, fragment, percent escapes or dot segments.
    public var path: String
    public var query: [QueryItem]
    /// Extra headers. `Authorization`, cookies, routing and framing headers are
    /// owned by the seam and refused here; `Accept` and `Content-Type` follow
    /// `accept` and `body`.
    public var headers: [String: String]
    public var body: Body?
    public var accept: Format
    public var evidence: Evidence
    /// The largest answer body this request takes, in bytes; nil takes the
    /// seam's own limit (32 MiB), and a larger value is held to it. An answer
    /// over the limit throws `.tooLarge`: the session refuses it from its
    /// `Content-Length`, or once more than the limit has arrived, without
    /// downloading the rest. A negative value takes no body at all.
    public var maximumResponseBytes: Int?

    public init(_ method: Method = .get, path: String, query: [QueryItem] = [], headers: [String: String] = [:],
                body: Body? = nil, accept: Format = .json, evidence: Evidence = .reachability,
                maximumResponseBytes: Int? = nil) {
        self.method = method
        self.path = path
        self.query = query
        self.headers = headers
        self.body = body
        self.accept = accept
        self.evidence = evidence
        self.maximumResponseBytes = maximumResponseBytes
    }

    /// A request whose body is `value` encoded as JSON.
    public static func json<Value: Encodable>(_ method: Method, path: String, body value: Value,
                                              query: [QueryItem] = [], accept: Format = .json,
                                              evidence: Evidence = .reachability,
                                              encoder: JSONEncoder = JSONEncoder()) throws -> NativeRequest {
        NativeRequest(method, path: path, query: query, body: .json(try encoder.encode(value)),
                      accept: accept, evidence: evidence)
    }
}

/// A server answer. Every status is returned, not thrown: callers decide what
/// a 404 or 409 means. Header names are lowercased. There is deliberately no
/// URL or `HTTPURLResponse`, because the route URL is a secret capability.
public struct NativeResponse: Sendable, Equatable {
    public let status: Int
    public let headers: [String: String]
    public let body: Data

    public init(status: Int, headers: [String: String] = [:], body: Data = Data()) {
        self.status = status
        self.headers = Dictionary(headers.map { ($0.key.lowercased(), $0.value) }, uniquingKeysWith: { first, _ in first })
        self.body = body
    }

    public var isSuccess: Bool { (200..<300).contains(status) }

    public func header(_ name: String) -> String? { headers[name.lowercased()] }

    /// Returns self for a 2xx answer, otherwise throws `NativeRequestError.http`.
    @discardableResult
    public func requireSuccess() throws -> NativeResponse {
        guard isSuccess else { throw NativeRequestError.http(status: status) }
        return self
    }

    public func decodeJSON<Value: Decodable>(_ type: Value.Type = Value.self,
                                             decoder: JSONDecoder = JSONDecoder()) throws -> Value {
        do { return try decoder.decode(Value.self, from: body) }
        catch { throw NativeRequestError.undecodable }
    }

    /// Decodes the server's `{"status": ..., "data": ...}` envelope and returns `data`.
    public func decodeEnvelope<Value: Decodable>(_ type: Value.Type = Value.self,
                                                 decoder: JSONDecoder = JSONDecoder()) throws -> Value {
        try decodeJSON(NativeEnvelope<Value>.self, decoder: decoder).data
    }
}

/// The server's JSON response envelope (`ApiResponse`).
public struct NativeEnvelope<Payload: Decodable>: Decodable {
    public let status: String?
    public let data: Payload
}
extension NativeEnvelope: Sendable where Payload: Sendable {}

/// Why a request or socket did not produce an answer.
public enum NativeRequestError: Error, Equatable, Sendable {
    /// No verified session: the session state is not `.ready`.
    case notReady
    /// The session it was sent under ended or was replaced before it finished.
    /// Its answer, if any, was dropped.
    case stale
    case invalidPath
    /// A header the seam owns, such as `Authorization`, `Cookie` or `Host`.
    case forbiddenHeader(String)
    /// A header name or value that is not a single safe HTTP token or line.
    case invalidHeader
    /// No answer arrived.
    case unreachable
    case tooLarge
    case undecodable
    /// `requireSuccess()` on a non-2xx answer.
    case http(status: Int)
    /// The socket closed or failed.
    case closed
    /// The server refused the WebSocket upgrade with this status.
    case rejected(status: Int)
    case unsupportedMessage
}

/// Opens a WebSocket over the session's route, with the session's bearer on
/// the upgrade request, as Android's `RemoteLink` does.
public struct NativeWebSocketRequest: Sendable, Equatable {
    public var path: String
    public var query: [NativeRequest.QueryItem]
    public var headers: [String: String]
    public var maximumMessageBytes: Int

    public init(path: String, query: [NativeRequest.QueryItem] = [], headers: [String: String] = [:],
                maximumMessageBytes: Int = 1 << 20) {
        self.path = path
        self.query = query
        self.headers = headers
        self.maximumMessageBytes = maximumMessageBytes
    }
}

public enum NativeWebSocketMessage: Sendable, Equatable {
    case text(String)
    case binary(Data)
}

/// The validated, credential-free parts of a request.
struct NativePreparedRequest: Sendable, Equatable {
    let method: String
    let path: String
    let query: [NativeRequest.QueryItem]
    let headers: [String: String]
    let body: Data?
    let evidence: NativeRequest.Evidence
    let replayAfterRefresh: Bool
    /// The largest answer body the host's exchange takes for this request:
    /// the request's `maximumResponseBytes` within 0...`maximumBodyBytes`.
    let responseLimit: Int

    static let maximumBodyBytes = 32 * 1024 * 1024
    static let flatBuffersMediaType = "application/x-flatbuffers"

    /// Owned by the seam, the route or the transport; never caller-supplied.
    private static let forbidden: Set<String> = [
        "authorization", "proxy-authorization", "cookie", "cookie2", "host", "origin", "connection",
        "upgrade", "keep-alive", "te", "trailer", "transfer-encoding", "content-length", "proxy-connection",
        "forwarded", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "accept", "content-type",
        "sec-websocket-key", "sec-websocket-version", "sec-websocket-extensions", "sec-websocket-accept",
        "x-ferrex-content-lease", "x-ferrex-verification-nonce",
    ]
    private static func isToken(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar {
        case "a"..."z", "A"..."Z", "0"..."9": return true
        default: return "!#$%&'*+-.^_`|~".unicodeScalars.contains(scalar)
        }
    }

    static func validate(path: String) throws {
        let segments = path.split(separator: "/", omittingEmptySubsequences: true)
        guard !segments.isEmpty, !path.contains("://"), segments.allSatisfy({ segment in
            segment != "." && segment != ".." && !segment.contains(where: { "%?#\\".contains($0) || $0.isNewline })
        }) else { throw NativeRequestError.invalidPath }
    }

    static func validate(headers: [String: String]) throws {
        for (name, value) in headers {
            guard !name.isEmpty, name.unicodeScalars.allSatisfy({ isToken($0) }) else { throw NativeRequestError.invalidHeader }
            guard !forbidden.contains(name.lowercased()) else { throw NativeRequestError.forbiddenHeader(name) }
            try validate(value: value)
        }
    }

    static func validate(value: String) throws {
        guard !value.unicodeScalars.contains(where: { $0 == "\r" || $0 == "\n" || $0 == "\0" }) else {
            throw NativeRequestError.invalidHeader
        }
    }

    init(_ request: NativeRequest) throws {
        try Self.validate(path: request.path)
        try Self.validate(headers: request.headers)
        var headers = request.headers
        switch request.accept {
        case .json: headers["Accept"] = "application/json"
        case .flatBuffers: headers["Accept"] = Self.flatBuffersMediaType
        case .mediaType(let value):
            guard !value.isEmpty else { throw NativeRequestError.invalidHeader }
            try Self.validate(value: value)
            headers["Accept"] = value
        }
        let payload: Data?
        switch request.body {
        case .json(let data)?:
            headers["Content-Type"] = "application/json"
            payload = data
        case .artwork(let data)?:
            guard !data.isEmpty, data.count <= 8 * 1024 * 1024 else { throw NativeRequestError.tooLarge }
            headers["Content-Type"] = "application/octet-stream"
            payload = data
        case .flatBuffers(let data)?:
            headers["Content-Type"] = Self.flatBuffersMediaType
            payload = data
        case nil:
            payload = nil
        }
        guard (payload?.count ?? 0) <= Self.maximumBodyBytes else { throw NativeRequestError.tooLarge }
        body = payload
        method = request.method.rawValue
        path = request.path
        query = request.query
        self.headers = headers
        evidence = request.evidence
        if case .artwork? = request.body { replayAfterRefresh = false }
        else { replayAfterRefresh = request.replayAfterRefresh }
        responseLimit = Self.responseLimit(request.maximumResponseBytes)
    }

    /// `requested` held to the seam's limit; nil takes the seam's limit.
    static func responseLimit(_ requested: Int?) -> Int {
        min(max(requested ?? maximumBodyBytes, 0), maximumBodyBytes)
    }

    init(_ request: NativeWebSocketRequest) throws {
        try Self.validate(path: request.path)
        try Self.validate(headers: request.headers)
        guard request.maximumMessageBytes > 0 else { throw NativeRequestError.tooLarge }
        method = "GET"
        path = request.path
        query = request.query
        headers = request.headers
        body = nil
        evidence = []
        replayAfterRefresh = false
        responseLimit = Self.maximumBodyBytes
    }

    var urlQuery: [URLQueryItem] { query.map { URLQueryItem(name: $0.name, value: $0.value) } }
}
