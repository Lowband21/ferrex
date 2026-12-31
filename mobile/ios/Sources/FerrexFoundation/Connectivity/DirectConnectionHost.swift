// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import FerrexConnectFfi

/// Owns the shared direct bridge and its HTTP session as one revocable unit.
/// All server/cache keys come from Rust's profile.identity, never route URLs.
@MainActor
public final class DirectConnectionHost {
    public enum Failure: Error {
        case stale, unavailable, invalidPath, http(Int)
        /// The answer was larger than the request accepts; the rest of it was
        /// not downloaded.
        case tooLarge
        /// `connect` could not reach a usable route; never carries the route.
        case refused(NativeConnectionFailure)
    }
    public var beforeInvalidate: (@MainActor () -> Void)?
    private var invalidating = false
    public private(set) var profile: ConnectionProfile?
    private var generation = UUID()
    private var bridge: DirectConnection?
    private var pathObserver: PlaybackDirectPaths?
    private var route: URL?
    private var session: BoundedRequestSession?
    /// Compiling a replay or matching an edition can outlive the ordinary
    /// two-minute deadline. Keep its route ownership and revocation identical.
    private var storySession: BoundedRequestSession?
    /// Long-lived sockets get their own session: the request session's
    /// 120-second resource timeout would end them.
    private var socketSession: URLSession?
    private var setup: PhoneTvSetup?
    private let redirects = RejectRedirects()

    public init() {}

    /// Keep a usable listener and its live streams across a path change.
    func networkChanged() {
        bridge?.networkChanged()
    }

    /// Revoke before account/server switches, loss of content authority or
    /// background suspension. Captured sessions cannot keep working.
    public func invalidate() {
        guard !invalidating else { return }
        invalidating = true
        defer { invalidating = false }
        beforeInvalidate?()
        generation = UUID()
        setup?.cancel()
        setup = nil
        pathObserver?.invalidate()
        pathObserver = nil
        bridge?.stop()
        bridge = nil
        session?.invalidateAndCancel()
        session = nil
        storySession?.invalidateAndCancel()
        storySession = nil
        socketSession?.invalidateAndCancel()
        socketSession = nil
        route = nil
        profile = nil
    }

    public func connect(input: String) async throws -> ConnectionProfile {
        try await open(input: input, reconnecting: false)
    }

    func reconnect(input: String) async throws -> ConnectionProfile {
        try await open(input: input, reconnecting: true)
    }

    private func open(input: String, reconnecting: Bool) async throws -> ConnectionProfile {
        let probe = PlaybackDiagnostics.shared.begin(.connection, classifyUse: true)
        var outcome: PlaybackDiagnostic.Outcome = .failed
        defer { probe?.finish(outcome) }
        invalidate()
        let attempt = generation
        let candidate: ConnectionProfile
        do {
            if isDirectoryConnectionLink(input: input) {
                candidate = try await resolveConnectionLink(input: input)
            } else {
                candidate = try connectionProfile(input: input)
            }
        } catch {
            if generation != attempt || error is CancellationError { outcome = .cancelled }
            if error is CancellationError { throw CancellationError() }
            throw Failure.refused(Self.classify(error))
        }
        try Task.checkCancellation()
        guard generation == attempt else { outcome = .cancelled; throw Failure.stale }
        do {
            let address: String
            if candidate.direct {
                let handle = try DirectConnection(input: candidate.savedEndpoint)
                bridge = handle // registered BEFORE any suspension
                if probe != nil {
                    let observer = PlaybackDirectPaths(reconnecting: reconnecting)
                    if handle.observePaths(observer: observer) { pathObserver = observer }
                }
                try await withTaskCancellationHandler {
                    try await handle.connect()
                } onCancel: {
                    handle.stop() // Rust stop is thread-safe and synchronous
                }
                address = handle.baseUrl()
            } else {
                address = candidate.savedEndpoint
            }
            try Task.checkCancellation()
            guard generation == attempt else { throw Failure.stale }
            guard let url = URL(string: address),
                  url.user == nil, url.password == nil, url.fragment == nil,
                  url.scheme == "https" || (candidate.direct && url.scheme == "http" && url.host == "127.0.0.1"
                    && url.port != nil && url.path.hasPrefix("/__ferrex_connect/"))
            else { throw Failure.refused(candidate.direct ? .directUnavailable : .insecureAddress) }
            let configuration = URLSessionConfiguration.ephemeral
            configuration.connectionProxyDictionary = [
                "HTTPEnable": 0, "HTTPSEnable": 0, "SOCKSEnable": 0,
                "ProxyAutoConfigEnable": 0, "ProxyAutoDiscoveryEnable": 0
            ]
            configuration.urlCache = nil
            configuration.urlCredentialStorage = nil
            configuration.httpCookieStorage = nil
            configuration.httpShouldSetCookies = false
            configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
            configuration.waitsForConnectivity = true
            configuration.timeoutIntervalForRequest = 30
            configuration.timeoutIntervalForResource = 120
            session = BoundedRequestSession(configuration: configuration)
            let story = configuration.copy() as! URLSessionConfiguration
            story.timeoutIntervalForRequest = 600
            // A comparison reads both cuts (up to five minutes each) and
            // allows an hour for the cancellable picture and sound match.
            story.timeoutIntervalForResource = 4_200
            storySession = BoundedRequestSession(configuration: story)
            let sockets = configuration.copy() as! URLSessionConfiguration
            sockets.waitsForConnectivity = false
            sockets.timeoutIntervalForRequest = 300
            sockets.timeoutIntervalForResource = 7 * 24 * 60 * 60
            socketSession = URLSession(configuration: sockets, delegate: redirects, delegateQueue: nil)
            route = url
            profile = candidate
            outcome = .completed
            return candidate
        } catch {
            if generation != attempt || error is CancellationError { outcome = .cancelled }
            if generation == attempt { invalidate() }
            // URL errors can embed the secret route; expose only typed failure.
            if error is CancellationError { throw CancellationError() }
            if case Failure.refused = error { throw error }
            throw Failure.refused(error is ConnectError ? Self.classify(error) : .unreachable)
        }
    }

    /// Typed and redacted: a profile's detail text is dropped with the error.
    static func classify(_ error: any Error) -> NativeConnectionFailure {
        guard let error = error as? ConnectError else { return .unreachable }
        switch error {
        case .InvalidProfile: return .invalidAddress
        case .CodeUnavailable: return .codeUnavailable
        case .NoDirectRoute: return .noDirectRoute
        case .IdentityMismatch: return .identityMismatch
        case .RuntimeUnavailable, .Unavailable, .Closed: return .directUnavailable
        }
    }

    /// The capability keeps the route generation and shared native lifetime.
    /// It deliberately has no printable URL or account credential property.
    public func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint {
        try lifetime.requireCurrent()
        guard route != nil else { throw Failure.unavailable }
        let expected = generation
        return NativeMediaEndpoint(mediaID: mediaID, lifetime: lifetime) { [weak self] in
            guard let self else { throw PlaybackTransportError.staleAuthority }
            return try self.resolveMedia(generation: expected, mediaID: mediaID)
        }
    }

    fileprivate func resolveMedia(generation expected: UUID, mediaID: UUID) throws -> URL {
        guard generation == expected, let route else { throw Failure.stale }
        return route.appendingPathComponent("api/v1/stream/" + mediaID.uuidString.lowercased())
    }

    /// API requests share the same route generation as native media. The
    /// lifecycle's own requests take an answer of any size.
    public func request(path: String, query: [URLQueryItem] = [], method: String = "GET", headers: [String: String] = [:], body: Data? = nil) async throws -> (Data, Int) {
        let answer = try await transfer(path: path, query: query, method: method, headers: headers, body: body, limit: nil)
        return (answer.body, answer.status)
    }

    /// Construct the one permitted playlist from typed identifiers. Never
    /// let a guide or a provider supply an absolute URL to a native decoder.
    func broadcastManifest(screen: UUID, key: UUID) throws -> URL {
        guard let route, !invalidating else { throw Failure.stale }
        return try Self.resolve(route: route,
                                path: "api/v1/live/screens/\(screen.uuidString.lowercased())/index.m3u8",
                                query: [URLQueryItem(name: "key", value: key.uuidString.lowercased())])
    }

    /// Only path components; callers cannot replace the capability authority
    /// or escape its prefix with an absolute URL, query or encoded separator.
    static func resolve(route: URL, path: String, query: [URLQueryItem]) throws -> URL {
        let components = path.split(separator: "/", omittingEmptySubsequences: true)
        guard !components.isEmpty,
              components.allSatisfy({ $0 != "." && $0 != ".." && !$0.contains("%") && !$0.contains("?") && !$0.contains("#") && !$0.contains("\\") }) else {
            throw Failure.invalidPath
        }
        var url = route
        for component in components { url.appendPathComponent(String(component)) }
        if !query.isEmpty {
            guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { throw Failure.invalidPath }
            parts.queryItems = query
            guard let queried = parts.url else { throw Failure.invalidPath }
            url = queried
        }
        return url
    }

    /// The same request with the answer's headers (names lowercased). The
    /// response URL is never returned: it is the secret route. An answer over
    /// `limit` bytes, held to the product seam's limit
    /// (`NativePreparedRequest.maximumBodyBytes`), is refused with `.tooLarge`
    /// before the rest of it is downloaded.
    func exchange(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                  limit: Int) async throws -> NativeExchange {
        try await transfer(path: path, query: query, method: method, headers: headers, body: body,
                           limit: NativePreparedRequest.responseLimit(limit))
    }

    private func transfer(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                          limit: Int?) async throws -> NativeExchange {
        let compiling = method == "POST" && (path == "api/v1/story/preview"
            || path == "api/v1/story/edits" || path.hasPrefix("api/v1/story/edits/"))
        guard let session = compiling ? storySession : session, let route else { throw Failure.unavailable }
        let attempt = generation
        return try await Self.exchange(in: session, route: route, path: path, query: query, method: method,
                                       headers: headers, body: body, limit: limit,
                                       isCurrent: { self.generation == attempt })
    }

    /// One request in `session` on `route`. `isCurrent` says whether the
    /// route generation it was sent under still holds: once it does not, the
    /// answer or failure is `.stale`. An answer over `limit` bytes (nil: no
    /// limit) is `.tooLarge`; no answer is `.unavailable`, never the URL error.
    static func exchange(in session: BoundedRequestSession, route: URL, path: String, query: [URLQueryItem],
                         method: String, headers: [String: String], body: Data?, limit: Int?,
                         isCurrent: () -> Bool) async throws -> NativeExchange {
        let url = try resolve(route: route, path: path, query: query)
        var request = URLRequest(url: url)
        if method == "POST", path.hasPrefix("api/v1/story/") {
            if path == "api/v1/story/preview" || path.hasSuffix("/window") { request.timeoutInterval = 150 }
            else if path == "api/v1/story/edits/align" { request.timeoutInterval = 4_200 }
            else if path.hasPrefix("api/v1/story/edits") { request.timeoutInterval = 600 }
        }
        // The picture behind the pages has a megabyte or two. A slow connection may pause on the way.
        if path.hasPrefix("api/v1/users/me/look/pictures/") { request.timeoutInterval = 90 }
        request.httpMethod = method
        request.httpBody = body
        request.allHTTPHeaderFields = headers
        do {
            let answer = try await session.load(request, limit: limit)
            guard isCurrent() else { throw Failure.stale }
            return answer
        } catch {
            if error is CancellationError { throw CancellationError() }
            if !isCurrent() { throw Failure.stale }
            if (error as? URLError)?.code == .cancelled, Task.isCancelled { throw CancellationError() }
            if let failure = error as? Failure { throw failure }
            throw Failure.unavailable
        }
    }

    /// A WebSocket on the current route: https becomes wss and the direct
    /// bridge's loopback http becomes ws. The task's URL never leaves Foundation.
    func openWebSocket(path: String, query: [URLQueryItem], headers: [String: String], maximumMessageBytes: Int) throws -> URLSessionWebSocketTask {
        guard let socketSession, let route else { throw Failure.unavailable }
        return try Self.webSocketTask(in: socketSession, route: route, path: path, query: query,
                                      headers: headers, maximumMessageBytes: maximumMessageBytes)
    }

    static func webSocketURL(route: URL, path: String, query: [URLQueryItem]) throws -> URL {
        let resolved = try resolve(route: route, path: path, query: query)
        guard var parts = URLComponents(url: resolved, resolvingAgainstBaseURL: false) else { throw Failure.invalidPath }
        switch parts.scheme {
        case "https": parts.scheme = "wss"
        case "http": parts.scheme = "ws"
        default: throw Failure.unavailable
        }
        guard let url = parts.url else { throw Failure.invalidPath }
        return url
    }

    static func webSocketTask(in session: URLSession, route: URL, path: String, query: [URLQueryItem],
                              headers: [String: String], maximumMessageBytes: Int) throws -> URLSessionWebSocketTask {
        var request = URLRequest(url: try webSocketURL(route: route, path: path, query: query))
        // The bridge refuses browser requests, so no Origin is ever added here.
        request.allHTTPHeaderFields = headers
        let task = session.webSocketTask(with: request)
        task.maximumMessageSize = maximumMessageBytes
        task.resume()
        return task
    }

    /// Existing Rust TV setup owns parsing, expiry and direct local transport.
    /// Cancellation/authority loss tears down the retained setup capability.
    /// `progress` receives `.connecting` while the phone reaches the TV; the
    /// first other update (or nil when interrupted) is returned.
    public func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)? = nil) async throws -> TvSetupUpdate? {
        guard let profile else { throw Failure.unavailable }
        let attempt = generation
        let created = try await sendTvSetup(invite: invite, link: profile.savedEndpoint)
        guard attempt == generation, !Task.isCancelled else {
            created.cancel()
            throw Failure.stale
        }
        setup?.cancel()
        setup = created
        defer { created.cancel(); if attempt == generation { setup = nil } }
        return try await withTaskCancellationHandler {
            while let update = try await created.nextUpdate() {
                try Task.checkCancellation()
                guard attempt == generation else { throw Failure.stale }
                if case .connecting = update { progress?(update); continue }
                return update
            }
            return nil
        } onCancel: { created.cancel() }
    }
}

@MainActor
public final class NativeMediaEndpoint: CustomStringConvertible, CustomDebugStringConvertible {
    private let resolveCurrentRoute: @MainActor () throws -> URL
    public let mediaID: UUID
    public let lifetime: NativeResourceLifetime
    init(mediaID: UUID, lifetime: NativeResourceLifetime, resolveCurrentRoute: @escaping @MainActor () throws -> URL) {
        self.mediaID = mediaID; self.lifetime = lifetime; self.resolveCurrentRoute = resolveCurrentRoute
    }
    public func resolve() throws -> URL {
        try lifetime.requireCurrent()
        return try resolveCurrentRoute()
    }
    nonisolated public var description: String { "NativeMediaEndpoint([REDACTED])" }
    nonisolated public var debugDescription: String { description }
}

/// One HTTP answer: body, status and lowercased header names.
struct NativeExchange: Sendable {
    let body: Data
    let status: Int
    let headers: [String: String]
}

private final class RejectRedirects: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
#endif
