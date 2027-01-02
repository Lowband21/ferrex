import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

public enum PlaybackTransportError: Error, Sendable, Equatable {
    case invalidTicket
    case invalidEndpoint
    case expired
    case proxyIsolationUnavailable
    case staleAuthority
    case renewalFailed
    /// The player could not continue the stream (unsupported, unreadable or
    /// lost). The session's authority is untouched.
    case streamFailed
    /// The server answered the ticket request with this refusal (a 4xx: the
    /// file is missing or gone, or access was refused; or an error of its
    /// own). A status code carries no secret, so it is passed through for the
    /// player's copy.
    case ticketRefused(status: Int)
    /// The server has given out a ticket, but not the stream, with this status.
    case streamRefused(status: Int)
    /// This account may see films, but not play them.
    case notAllowed
    /// The server could not be asked for the first ticket (no answer), or the
    /// local engine could not read the file's bytes (no answer, a timeout, or
    /// an answer that was not the requested range).
    /// Nothing about the file was decided; asking again may succeed.
    case ticketUnavailable
    /// The connection does not even carry the least that the server makes of a
    /// film.
    case tooSlow
    /// Nothing on this device shows the file, in whatever form. The server's
    /// sentence for the viewer, which names formats only.
    case unsupported(String)
    /// The same, but only because the server has too much to do to convert it.
    case busy(String)
}

/// A ticket source throws this when the server could not be asked: no answer,
/// a route being redialed, or a server error. A scheduled renewal asks again,
/// backing off, while the current grant's cutoff stays armed; a refusal, an
/// invalid ticket or a revoked lifetime still ends playback at once.
struct PlaybackTicketUnavailable: Error, Sendable {
    /// The server's own error. Nil when nobody answered.
    var status: Int?

    /// What a start says of it, which has nothing to go on with meanwhile.
    var atStart: PlaybackTransportError { status.map { .ticketRefused(status: $0) } ?? .ticketUnavailable }
}

/// A file-relative interval from this episode's authorized ticket.
public struct EpisodeMarker: Decodable, Equatable, Sendable {
    public let kind: String
    public let startMs: UInt64
    public let endMs: UInt64

    enum CodingKeys: String, CodingKey {
        case kind, startMs = "start_ms", endMs = "end_ms"
    }

    public func active(seconds: Double, duration: Double?) -> Bool {
        guard let duration, duration.isFinite, seconds.isFinite,
              ["opening", "ending", "recap"].contains(kind),
              startMs < endMs, endMs <= 86_400_000 else { return false }
        let end = Double(endMs) / 1000
        return seconds >= Double(startMs) / 1000 && seconds < end && end < duration
    }
}

/// Decode the `data` field of GET /api/v1/stream/{media}/ticket?transport=cookie_v1.
/// The request itself must use the active authenticated session. This value is
/// never persisted or used as account authority.
public struct PlaybackCookieTicket: Decodable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let accessToken: String
    public let expiresIn: Int
    let transport: String
    let cookieName: String
    /// What this account hears and reads unless the viewer says otherwise.
    let defaults: Defaults?
    let episodeSequence: EpisodeSequence?

    struct EpisodeSequence: Decodable, Sendable {
        let episodes: [String]
        /// Only the viewer goes on after these: a number is missing next, or the same file.
        let stopAfter: [String]?
        let dialogue: String?
        let markers: [EpisodeMarker]?

        enum CodingKeys: String, CodingKey {
            case episodes, dialogue, markers
            case stopAfter = "stop_after"
        }
    }

    struct Defaults: Decodable, Equatable, Sendable {
        let language: String?
        let region: String?
        let subtitleMode: String?
        enum CodingKeys: String, CodingKey {
            case language, region
            case subtitleMode = "subtitle_mode"
        }
    }

    enum CodingKeys: String, CodingKey {
        case accessToken = "access_token"
        case expiresIn = "expires_in"
        case transport
        case cookieName = "cookie_name"
        case defaults = "playback_defaults"
        case episodeSequence = "episode_sequence"
    }

    public var description: String { "PlaybackCookieTicket([REDACTED])" }
    public var debugDescription: String { description }
}

/// Retain this only for the lifetime of one asset. The path includes any reverse
/// proxy prefix or direct bridge capability. Never log the endpoint or cookie.
public struct PlaybackCookieLease: CustomStringConvertible, CustomDebugStringConvertible {
    let url: URL
    /// A session-only cookie: it carries no client-side expiry, because the
    /// server may renew the same grant in place for an asset that already
    /// holds it. The grant's window is `expiresAt`/`lifetime`, enforced by the
    /// server on every request and by the transport's local cutoff.
    let cookie: HTTPCookie
    public let mediaID: UUID
    /// End of the grant's current window, from this ticket.
    public let expiresAt: Date
    public let lifetime: Duration
    let direct: Bool

    public var description: String { "PlaybackCookieLease([REDACTED])" }
    public var debugDescription: String { description }

    /// `requestStartedAt` must be sampled BEFORE requesting the ticket. Using the
    /// response receipt time would incorrectly extend its lifetime by network delay.
    /// `elapsed` must come from a suspend-inclusive monotonic clock.
    public init(ticket: PlaybackCookieTicket, mediaID: UUID, url: URL,
                requestStartedAt: Date, elapsed: Duration) throws {
        guard ticket.transport == "cookie_v1", ticket.cookieName == "ferrex_playback_v1",
              (1...300).contains(ticket.expiresIn), elapsed >= .zero,
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.user == nil, components.password == nil, components.fragment == nil,
              let host = components.host, !host.isEmpty,
              components.percentEncodedPath == components.path,
              !components.path.split(separator: "/").contains(where: { $0 == "." || $0 == ".." }),
              components.path.lowercased().hasSuffix("/api/v1/stream/\(mediaID.uuidString.lowercased())")
        else { throw PlaybackTransportError.invalidEndpoint }
        let fields = ticket.accessToken.split(separator: ".", omittingEmptySubsequences: false)
        guard fields.count == 4, fields[0] == "fp1", UUID(uuidString: String(fields[1])) == mediaID,
              UUID(uuidString: String(fields[2])) != nil, fields[3].utf8.count == 43,
              fields[3].utf8.allSatisfy({ (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95 })
        else { throw PlaybackTransportError.invalidTicket }
        let query = components.queryItems ?? []
        guard Set(query.map(\.name)).count == query.count,
              query.allSatisfy({ $0.name == "transcode_session" || $0.name == "asset" }),
              query.first(where: { $0.name == "transcode_session" }).map({ UUID(uuidString: $0.value ?? "") != nil }) ?? true,
              query.first(where: { $0.name == "asset" }).map({ value in
                  guard let asset = value.value, !asset.isEmpty else { return false }
                  return asset.utf8.allSatisfy { (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 46 || $0 == 95 }
              }) ?? true
        else { throw PlaybackTransportError.invalidEndpoint }
        let direct = components.scheme == "http" && host == "127.0.0.1"
            && components.port != nil && components.path.hasPrefix("/__ferrex_connect/")
        guard components.scheme == "https" || direct else { throw PlaybackTransportError.invalidEndpoint }
        let lifetime = Duration.seconds(ticket.expiresIn) - elapsed
        guard lifetime > .seconds(5) else { throw PlaybackTransportError.expired }
        let expiry = requestStartedAt.addingTimeInterval(TimeInterval(ticket.expiresIn))
        // Version 1's documented Port attribute adds port scoping. OriginURL
        // derives a host cookie; never use a wildcard/domain-wide cookie.
        var properties: [HTTPCookiePropertyKey: Any] = [
            .name: ticket.cookieName, .value: ticket.accessToken, .originURL: url,
            .path: components.path, .version: "1", .port: String(components.port ?? 443),
            .discard: "TRUE"
        ]
        if !direct { properties[.secure] = "TRUE" }
        guard let cookie = HTTPCookie(properties: properties),
              cookie.domain == host, cookie.path == components.path,
              cookie.portList?.map(\.intValue) == [components.port ?? 443],
              cookie.isSecure == !direct
        else { throw PlaybackTransportError.invalidTicket }
        self.url = url
        self.cookie = cookie
        self.mediaID = mediaID
        self.expiresAt = expiry
        self.lifetime = lifetime
        self.direct = direct
    }

    /// Whether this lease is `current`'s grant renewed in place: the same
    /// credential for the same media and exact endpoint, so an asset that
    /// already sends `current`'s cookie stays authorized under this window.
    /// That holds only while that cookie has no client-side expiry of its own.
    func renews(_ current: PlaybackCookieLease) -> Bool {
        mediaID == current.mediaID && url == current.url && current.cookie.expiresDate == nil
            && cookie.name == current.cookie.name && cookie.value == current.cookie.value
    }

    /// One small answer from the film's own address, such as a subtitle file. `address` is what the server said to add
    /// to it. Never an error that names the address or the cookie.
    @MainActor
    func fetch(_ address: String? = nil, limit: Int) async throws -> (body: Data, answer: HTTPURLResponse) {
        guard Date() < expiresAt, let url = address.map({ URL(string: $0, relativeTo: self.url)?.absoluteURL }) ?? self.url,
              url.path == self.url.path, url.host == self.url.host, url.port == self.url.port, url.scheme == self.url.scheme
        else { throw LocalMediaError.revoked }
        var request = URLRequest(url: url, timeoutInterval: 10)
        for (name, value) in HTTPCookie.requestHeaderFields(with: [cookie]) { request.setValue(value, forHTTPHeaderField: name) }
        let session = URLSession(configuration: Self.isolated, delegate: StayingRequests(), delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        guard let (body, answer) = try? await session.data(for: request), let answer = answer as? HTTPURLResponse else {
            try Task.checkCancellation()
            throw LocalMediaError.unreachable
        }
        guard body.count <= limit else { throw LocalMediaError.invalidResponse }
        return (body, answer)
    }

    /// How fast the original comes, by its first `most` bytes at the most and for no longer than `limit`. Nil when it
    /// does not come. The very first ones do not count: buffers on the way hand them over faster than the connection
    /// could. Nor does the time until something comes: a disk may have to start for it.
    @MainActor
    func measure(_ most: UInt64, within limit: Duration) async -> (bytes: UInt64, ms: UInt64)? {
        guard Date() < expiresAt, most > 0, var address = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return nil }
        address.query = nil
        guard let original = address.url else { return nil }
        var request = URLRequest(url: original, timeoutInterval: 10)
        request.setValue("bytes=0-\(most - 1)", forHTTPHeaderField: "Range")
        for (name, value) in HTTPCookie.requestHeaderFields(with: [cookie]) { request.setValue(value, forHTTPHeaderField: name) }
        let scale = Scale(first: limit / 5, limit: limit)
        let session = URLSession(configuration: Self.isolated, delegate: scale, delegateQueue: nil)
        defer { session.finishTasksAndInvalidate() }
        let task = session.dataTask(with: request)
        let end = Task {
            try await Task.sleep(for: limit * 2)
            task.cancel()
        }
        defer { end.cancel() }
        return await scale.weigh(task)
    }

    /// No shared cookies, credentials, cache or proxy for a request that carries the cookie itself.
    static var isolated: URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.connectionProxyDictionary = [:]
        return configuration
    }

    static func containsEnabledProxy(_ settings: [String: Any]) -> Bool {
        let switches = ["HTTPEnable", "HTTPSEnable", "SOCKSEnable", "FTPEnable",
                        "ProxyAutoConfigEnable", "ProxyAutoDiscoveryEnable"]
        for (key, value) in settings {
            if switches.contains(key), let number = value as? NSNumber, number.boolValue { return true }
            if key == "ProxyAutoConfigURLString", let value = value as? String, !value.isEmpty { return true }
            if let nested = value as? [String: Any], containsEnabledProxy(nested) { return true }
        }
        return false
    }
}

/// The cookie goes nowhere but to the address it was made for.
private class StayingRequests: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

/// Counts what comes of one part of a file, and in what time.
private final class Scale: StayingRequests, URLSessionDataDelegate, @unchecked Sendable {
    typealias Weight = (bytes: UInt64, ms: UInt64)
    /// So many bytes are the first ones, or as many as come in so little time.
    private static let first = 1 << 20
    private let firstTime: Duration
    private let limit: Duration
    private let lock = NSLock()
    private var answer: CheckedContinuation<Weight?, Never>?
    private var asked = ContinuousClock.now
    private var began: ContinuousClock.Instant?
    private var skipped = 0
    private var bytes: UInt64 = 0
    private var since: ContinuousClock.Instant?

    init(first: Duration, limit: Duration) {
        firstTime = first
        self.limit = limit
    }

    func weigh(_ task: URLSessionDataTask) async -> Weight? {
        await withCheckedContinuation { answer in
            lock.withLock {
                self.answer = answer
                asked = .now
            }
            task.resume()
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        completionHandler((response as? HTTPURLResponse)?.statusCode == 206 ? .allow : .cancel)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let enough = lock.withLock {
            let now = ContinuousClock.now
            let start = began ?? now
            began = start
            if skipped < Self.first, now < start + firstTime {
                skipped += data.count
                since = now
            } else { bytes += UInt64(data.count) }
            return now >= start + limit
        }
        if enough { dataTask.cancel() }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        let (answer, weight) = lock.withLock { () -> (CheckedContinuation<Weight?, Never>?, Weight?) in
            defer { self.answer = nil }
            guard let since else { return (self.answer, nil) }
            // A fast connection can hand over everything in one go, and leave next to nothing to weigh after the first
            // bytes. Then all of it counts, from the moment it was asked for.
            let atOnce = error == nil && bytes < UInt64(skipped) / 4
            let took = (atOnce ? asked : since).duration(to: .now).components
            return (self.answer, (atOnce ? bytes + UInt64(skipped) : bytes,
                                  UInt64(took.seconds) * 1000 + UInt64(took.attoseconds / 1_000_000_000_000_000)))
        }
        answer?.resume(returning: weight)
    }
}
