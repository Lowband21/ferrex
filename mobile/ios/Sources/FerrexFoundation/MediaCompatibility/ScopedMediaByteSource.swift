import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// One media identity, one exact endpoint, one in-memory chunk (at most 1 MiB).
/// Renewal updates only the scoped cookie; it cannot change the media or origin.
/// Every read, including cache hits, checks the suspend-inclusive lease cutoff.
public final class ScopedMediaByteSource: MediaByteSource, @unchecked Sendable {
    private let lock = NSLock()
    private let clock = ContinuousClock()
    private let endpoint: URL
    private let mediaID: UUID
    private let authorization: @Sendable () -> Bool
    private let diagnostics: PlaybackDiagnostics
    private var cookie: String
    private var deadline: ContinuousClock.Instant
    private var revoked = false
    private var pending: MediaRangeRequest?
    private var cache = Data()
    private var cacheOffset: UInt64 = 0
    private var total: UInt64?
    private var validator: String?

    public init(lease: PlaybackCookieLease, validUntil: ContinuousClock.Instant,
                diagnostics: PlaybackDiagnostics = .shared,
                authorization: @escaping @Sendable () -> Bool) throws {
        self.diagnostics = diagnostics
        guard authorization(), clock.now < validUntil, Date() < lease.expiresAt else { throw LocalMediaError.revoked }
        self.authorization = authorization
        // HLS/remote playlists are not fed to the generic local decoder. It gets
        // only the source object's bounded bytes, never subordinate resources.
        guard lease.url.query == nil else { throw PlaybackTransportError.invalidEndpoint }
        endpoint = lease.url
        mediaID = lease.mediaID
        cookie = HTTPCookie.requestHeaderFields(with: [lease.cookie])["Cookie"] ?? ""
        guard !cookie.isEmpty else { throw PlaybackTransportError.invalidTicket }
        deadline = min(validUntil, clock.now.advanced(by: lease.lifetime))
    }
    public func renew(lease: PlaybackCookieLease, validUntil: ContinuousClock.Instant) throws {
        try lock.withLock {
            guard !revoked, authorization(), clock.now < deadline else { throw LocalMediaError.revoked }
            guard clock.now < validUntil, Date() < lease.expiresAt else { throw LocalMediaError.revoked }
            guard lease.url == endpoint, lease.mediaID == mediaID else { throw PlaybackTransportError.invalidEndpoint }
            cookie = HTTPCookie.requestHeaderFields(with: [lease.cookie])["Cookie"] ?? ""
            guard !cookie.isEmpty else { throw PlaybackTransportError.invalidTicket }
            deadline = min(validUntil, clock.now.advanced(by: lease.lifetime))
        }
    }
    /// A delegate callback can already be enqueued when the owner withdraws
    /// the lease. Only report milestones for our still-current initial read.
    fileprivate func mayReport(_ request: MediaRangeRequest) -> Bool {
        lock.withLock { pending === request && !revoked && authorization() && clock.now < deadline }
    }

    public func invalidate() {
        let request = lock.withLock {
            revoked = true
            cookie = ""
            cache.removeAll(keepingCapacity: false)
            let request = pending
            pending = nil
            return request
        }
        request?.cancel()
    }
    public func read(offset: UInt64, count: Int) throws -> Data {
        guard count > 0, count <= 1024 * 1024, offset <= UInt64.max - UInt64(count) else {
            throw LocalMediaError.invalidRange
        }
        let prepared: (Data?, MediaRangeRequest?) = try lock.withLock {
            guard !revoked, authorization(), clock.now < deadline else { throw LocalMediaError.revoked }
            if let total, offset >= total { return (Data(), nil) }
            if offset >= cacheOffset, offset - cacheOffset < UInt64(cache.count) {
                let start = Int(offset - cacheOffset)
                return (cache.subdata(in: start..<min(start + count, cache.count)), nil)
            }
            guard pending == nil else { throw LocalMediaError.invalidRange }
            let size = min(UInt64(1024 * 1024), (total ?? UInt64.max) - offset)
            var request = URLRequest(url: endpoint)
            request.setValue("bytes=\(offset)-\(offset + size - 1)", forHTTPHeaderField: "Range")
            request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
            request.setValue(cookie, forHTTPHeaderField: "Cookie")
            if let validator { request.setValue(validator, forHTTPHeaderField: "If-Range") }
            let remaining = clock.now.duration(to: deadline).components
            let seconds = Double(remaining.seconds) + Double(remaining.attoseconds) / 1e18
            request.timeoutInterval = min(15, max(0.001, seconds))
            let operation = MediaRangeRequest(request: request, offset: offset, limit: Int(size), expectedTotal: total,
                                              validator: validator, owner: self,
                                              probe: total == nil ? diagnostics.begin(.firstRangeBody, engine: .local,
                                                                                     classifyUse: true) : nil)
            pending = operation
            return (nil, operation)
        }
        if let bytes = prepared.0 { return bytes }
        guard let operation = prepared.1 else { throw LocalMediaError.invalidResponse }
        do {
            let result = try operation.execute()
            let prefix = try lock.withLock {
                if pending === operation { pending = nil }
                guard !revoked, authorization(), clock.now < deadline else { throw LocalMediaError.revoked }
                total = result.total
                validator = result.validator
                cacheOffset = offset
                cache = result.bytes
                return Data(cache.prefix(count))
            }
            operation.probe?.finish(body: .init(result.bytes.count))
            return prefix
        } catch {
            lock.withLock { if pending === operation { pending = nil } }
            operation.probe?.finish((error as? LocalMediaError) == .revoked ? .cancelled : .failed)
            throw error
        }
    }
}

private final class MediaRangeRequest: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    struct Result { let bytes: Data; let total: UInt64; let validator: String? }
    private let lock = NSLock()
    private let done = DispatchSemaphore(value: 0)
    private let request: URLRequest
    private let offset: UInt64
    private let limit: Int
    private let expectedTotal: UInt64?
    private let validator: String?
    private var bytes = Data()
    private var total: UInt64?
    private var responseValidator: String?
    private var expectedBytes: Int?
    private var failure: Error?
    private var finished = false
    private var session: URLSession?
    let probe: PlaybackDiagnostics.Span?
    private weak var owner: ScopedMediaByteSource?
    init(request: URLRequest, offset: UInt64, limit: Int, expectedTotal: UInt64?, validator: String?,
         owner: ScopedMediaByteSource, probe: PlaybackDiagnostics.Span?) {
        self.owner = owner
        self.probe = probe
        self.request = request; self.offset = offset; self.limit = limit
        self.expectedTotal = expectedTotal; self.validator = validator
    }
    func execute() throws -> Result {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.connectionProxyDictionary = [:]
        configuration.timeoutIntervalForResource = request.timeoutInterval
        let active = URLSession(configuration: configuration, delegate: self, delegateQueue: nil)
        let task = lock.withLock { () -> URLSessionDataTask? in
            if finished { return nil }
            // Publish the session only after its task exists. Invalidation can
            // then cancel/resume that task safely, never create a task on an
            // already-invalidated Foundation session.
            let task = active.dataTask(with: request)
            session = active
            return task
        }
        guard let task else { active.invalidateAndCancel(); throw LocalMediaError.revoked }
        task.resume()
        // No complete answer in time: the server could not be read.
        if done.wait(timeout: .now() + request.timeoutInterval) == .timedOut { cancel(because: .unreachable) }
        active.invalidateAndCancel()
        return try lock.withLock {
            session = nil
            if let failure { throw failure }
            // A body shorter than its range: the answer was cut off.
            guard let total, expectedBytes == bytes.count else { throw LocalMediaError.unreachable }
            return Result(bytes: bytes, total: total, validator: responseValidator)
        }
    }
    /// Ends the request: `.revoked` when the source is invalidated, and
    /// `.unreachable` when the answer did not arrive or was not the range asked.
    func cancel(because reason: LocalMediaError = .revoked) {
        let active = lock.withLock { () -> URLSession? in
            if !finished { finished = true; failure = reason; bytes.removeAll(); done.signal() }
            return session
        }
        active?.invalidateAndCancel()
    }
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        let allowed = lock.withLock { () -> Bool in
            guard !finished, let http = response as? HTTPURLResponse,
                  http.statusCode == 206, http.url == request.url,
                  http.value(forHTTPHeaderField: "Content-Encoding").map({ $0 == "identity" }) ?? true,
                  let field = http.value(forHTTPHeaderField: "Content-Range"), field.hasPrefix("bytes ") else { return false }
            let parts = field.dropFirst(6).split(separator: "/")
            guard parts.count == 2, let size = UInt64(parts[1]) else { return false }
            let range = parts[0].split(separator: "-")
            guard range.count == 2, let first = UInt64(range[0]), let last = UInt64(range[1]),
                  first == offset, last >= first, last < size, last - first < UInt64(limit),
                  expectedTotal.map({ $0 == size }) ?? true else { return false }
            let tag = http.value(forHTTPHeaderField: "ETag").flatMap { $0.hasPrefix("W/") ? nil : $0 }
            guard validator.map({ $0 == tag }) ?? true else { return false }
            total = size; responseValidator = tag; expectedBytes = Int(last - first + 1)
            return true
        }
        if allowed, let probe, owner?.mayReport(self) == true { probe.mark(.rangeHeaders) }
        completionHandler(allowed ? .allow : .cancel)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let first = lock.withLock { () -> Bool? in
            guard !finished, let expectedBytes, data.count <= expectedBytes - bytes.count else { return nil }
            let first = bytes.isEmpty && !data.isEmpty
            bytes.append(data)
            return first
        }
        guard let first else { cancel(because: .unreachable); return }
        if first, let probe, owner?.mayReport(self) == true { probe.mark(.firstMediaData) }
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.withLock {
            guard !finished else { return }
            finished = true
            // Never expose URLSession errors containing credential-bearing URLs.
            // No answer, a dropped connection, a timeout, and an answer refused
            // above (an error status, a redirect, a changed object) all mean
            // the bytes could not be read; they say nothing about the file.
            if error != nil { failure = LocalMediaError.unreachable; bytes.removeAll() }
            done.signal()
        }
    }
}
