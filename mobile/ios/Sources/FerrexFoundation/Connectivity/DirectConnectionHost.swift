// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import FerrexConnectFfi

/// Owns the shared direct bridge and its HTTP session as one revocable unit.
/// All server/cache keys come from Rust's profile.identity, never route URLs.
@MainActor
public final class DirectConnectionHost {
    public enum Failure: Error { case stale, unavailable, invalidPath, http(Int) }
    public var beforeInvalidate: (@MainActor () -> Void)?
    private var invalidating = false
    public private(set) var profile: ConnectionProfile?
    private var generation = UUID()
    private var bridge: DirectConnection?
    private var route: URL?
    private var session: URLSession?
    private var setup: PhoneTvSetup?
    private let redirects = RejectRedirects()

    public init() {}

    /// Revoke before account/server switches, loss of content authority, path
    /// changes or background suspension. Captured sessions cannot keep working.
    public func invalidate() {
        guard !invalidating else { return }
        invalidating = true
        defer { invalidating = false }
        beforeInvalidate?()
        generation = UUID()
        setup?.cancel()
        setup = nil
        bridge?.stop()
        bridge = nil
        session?.invalidateAndCancel()
        session = nil
        route = nil
        profile = nil
    }

    public func connect(input: String) async throws -> ConnectionProfile {
        invalidate()
        let attempt = generation
        let candidate: ConnectionProfile
        if isDirectoryConnectionLink(input: input) {
            candidate = try await resolveConnectionLink(input: input)
        } else {
            candidate = try connectionProfile(input: input)
        }
        try Task.checkCancellation()
        guard generation == attempt else { throw Failure.stale }
        do {
            let address: String
            if candidate.direct {
                let handle = try DirectConnection(input: candidate.savedEndpoint)
                bridge = handle // registered BEFORE any suspension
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
            else { throw Failure.unavailable }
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
            session = URLSession(configuration: configuration, delegate: redirects, delegateQueue: nil)
            route = url
            profile = candidate
            return candidate
        } catch {
            if generation == attempt { invalidate() }
            // URL errors can embed the secret route; expose only typed failure.
            if error is CancellationError { throw CancellationError() }
            throw Failure.unavailable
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

    /// API requests share the same route generation as native media.
    public func request(path: String, query: [URLQueryItem] = [], method: String = "GET", headers: [String: String] = [:], body: Data? = nil) async throws -> (Data, Int) {
        guard let session, let route else { throw Failure.unavailable }
        // Only path components; callers cannot replace the capability authority
        // or escape its prefix with an absolute URL, query or encoded separator.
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
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.httpBody = body
        request.allHTTPHeaderFields = headers
        let attempt = generation
        do {
            let (data, response) = try await session.data(for: request)
            guard attempt == generation else { throw Failure.stale }
            guard let response = response as? HTTPURLResponse else { throw Failure.unavailable }
            return (data, response.statusCode)
        } catch {
            if error is CancellationError { throw CancellationError() }
            if attempt != generation { throw Failure.stale }
            throw Failure.unavailable
        }
    }

    /// Existing Rust TV setup owns parsing, expiry and direct local transport.
    /// Cancellation/authority loss tears down the retained setup capability.
    public func sendToTV(invite: String) async throws -> TvSetupUpdate? {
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
                if case .connecting = update { continue }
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

private final class RejectRedirects: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
#endif
