import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// One ephemeral connection pool for one exact endpoint. Read ahead only on
/// sequential access to a tagged object, with at most three requests at once.
/// Never give the decoder a partially validated response.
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
    private static let block: UInt64 = 1024 * 1024
    private static let parallelism = 3
    private var maximumAhead = 24
    private let delegate = MediaRangeDelegate()
    private let session: URLSession
    private var pending: MediaRangeRequest?
    private var ahead: [MediaRangeRequest] = []
    private var targetBlocks = parallelism
    private var consumedAt: ContinuousClock.Instant?
    private var filledForBlock = false
    private var lastEnd: UInt64?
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
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.connectionProxyDictionary = [:]
        configuration.timeoutIntervalForResource = 15
        configuration.httpMaximumConnectionsPerHost = Self.parallelism
        session = URLSession(configuration: configuration, delegate: delegate, delegateQueue: nil)
    }
    deinit { session.invalidateAndCancel() }

    public func renew(lease: PlaybackCookieLease, validUntil: ContinuousClock.Instant) throws {
        try lock.withLock {
            guard !revoked, authorization(), clock.now < deadline else { throw LocalMediaError.revoked }
            guard clock.now < validUntil, Date() < lease.expiresAt else { throw LocalMediaError.revoked }
            guard lease.url == endpoint, lease.mediaID == mediaID else { throw PlaybackTransportError.invalidEndpoint }
            let next = HTTPCookie.requestHeaderFields(with: [lease.cookie])["Cookie"] ?? ""
            guard !next.isEmpty else { throw PlaybackTransportError.invalidTicket }
            // Speculative tasks created close to the old deadline can have
            // a shorter timeout than the renewed grant.
            if cookie != next || clock.now.duration(to: deadline) < .seconds(15) { discardAhead() }
            cookie = next
            deadline = min(validUntil, clock.now.advanced(by: lease.lifetime))
        }
    }
    /// A delegate callback can already be enqueued when the owner withdraws
    /// the lease. Only report milestones for our still-current initial read.
    fileprivate func mayReport(_ request: MediaRangeRequest) -> Bool {
        lock.withLock { pending === request && !revoked && authorization() && clock.now < deadline }
    }

    public func invalidate() {
        let first = lock.withLock {
            guard !revoked else { return false }
            revoked = true
            cookie = ""
            cache = Data()
            pending?.cancel()
            pending = nil
            discardAhead()
            return true
        }
        if first { session.invalidateAndCancel() }
    }

    // Below, only the decoder's input thread waits for a range, outside the
    // source lock. Tasks and their callback destinations are paired before
    // resume so closing an item cannot race task creation on a dead session.
    private func start(_ offset: UInt64) -> MediaRangeRequest {
        let size = min(Self.block, (total ?? UInt64.max) - offset)
        var request = URLRequest(url: endpoint)
        request.setValue("bytes=\(offset)-\(offset + size - 1)", forHTTPHeaderField: "Range")
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        request.setValue(cookie, forHTTPHeaderField: "Cookie")
        if let validator { request.setValue(validator, forHTTPHeaderField: "If-Range") }
        let remaining = clock.now.duration(to: deadline).components
        let seconds = Double(remaining.seconds) + Double(remaining.attoseconds) / 1e18
        request.timeoutInterval = min(15, max(0.001, seconds))
        let task = session.dataTask(with: request)
        let operation = MediaRangeRequest(request: request, task: task, offset: offset, limit: Int(size),
                                          expectedTotal: total, validator: validator, owner: self,
                                          probe: total == nil ? diagnostics.begin(.firstRangeBody, engine: .local,
                                                                                 classifyUse: true) : nil)
        delegate.register(operation, for: task)
        task.resume()
        return operation
    }

    private func discardAhead() {
        for operation in ahead { operation.cancel() }
        ahead.removeAll(keepingCapacity: true)
        targetBlocks = Self.parallelism
        consumedAt = nil
        filledForBlock = false
    }

    /// Give the reserve back on a memory warning. Keep the current
    /// block, demand read and near-term ranges, and stay small until
    /// the next installation.
    func conserveMemory() {
        lock.withLock {
            maximumAhead = Self.parallelism
            targetBlocks = maximumAhead
            while ahead.count > maximumAhead { ahead.removeLast().cancel() }
        }
    }

    /// Three MiB cover only a quarter second at 100 Mbit/s. Grow the
    /// reserve by at most one block per block consumed, aiming for one to
    /// two seconds between the network and decoder. A probe, seek or slow
    /// stream never immediately schedules a large buffer.
    private func consumedBlock() {
        let now = clock.now
        defer { consumedAt = now }
        guard let consumedAt else { return }
        let coverage = consumedAt.duration(to: now) * targetBlocks
        if coverage < .seconds(1) { targetBlocks = min(maximumAhead, targetBlocks + 1) }
        if coverage > .seconds(2) { targetBlocks = max(Self.parallelism, targetBlocks - 1) }
    }

    private func cachedBytes(offset: UInt64, count: Int) throws -> Data {
        let first = Int(offset - cacheOffset)
        let end = min(first + count, cache.count)
        defer { lastEnd = cacheOffset + UInt64(end) }
        // A sniff or a one-off demuxer probe at the tail gets just its own
        // block. The next adjacent read establishes forward consumption.
        if !filledForBlock, offset == lastEnd, let total, validator != nil {
            var next = cacheOffset + UInt64(cache.count)
            if let first = ahead.first, first.offset != next { discardAhead() }
            filledForBlock = true
            next = ahead.last?.end ?? next
            // Count tasks independently of HTTP connection limits. A
            // multiplexed connection can carry many requests at once.
            var slots = Self.parallelism
            for operation in ahead where operation.inFlight { slots -= 1 }
            while slots > 0 && next < total && ahead.count < targetBlocks && authorization() && clock.now < deadline {
                let operation = start(next)
                ahead.append(operation)
                next = operation.end
                slots -= 1
            }
        }
        guard authorization(), clock.now < deadline else {
            discardAhead()
            throw LocalMediaError.revoked
        }
        // The input stream copies this slice straight into VLC's buffer.
        // Avoid allocating another Data for every small decoder read.
        return cache[first..<end]
    }

    public func read(offset: UInt64, count: Int) throws -> Data {
        guard count > 0, count <= 1024 * 1024, offset <= UInt64.max - UInt64(count) else {
            throw LocalMediaError.invalidRange
        }
        let prepared: (Data?, MediaRangeRequest?) = try lock.withLock {
            guard !revoked, authorization(), clock.now < deadline else { throw LocalMediaError.revoked }
            guard pending == nil else { throw LocalMediaError.invalidRange }
            if let total, offset >= total { return (Data(), nil) }
            if offset >= cacheOffset, offset - cacheOffset < UInt64(cache.count) {
                return (try cachedBytes(offset: offset, count: count), nil)
            }
            let operation: MediaRangeRequest
            if let index = ahead.firstIndex(where: { $0.offset <= offset && offset < $0.end }) {
                // The demuxer can skip over padding or an unwanted track.
                // Keep the range containing its next byte, even mid-block.
                for skipped in ahead.prefix(index) { skipped.cancel() }
                ahead.removeFirst(index)
                operation = ahead.removeFirst()
                consumedBlock()
            } else {
                // A seek takes priority over speculative reads. Late callbacks
                // can only complete their original task, never its replacement.
                discardAhead()
                operation = start(offset)
            }
            pending = operation
            return (nil, operation)
        }
        if let bytes = prepared.0 { return bytes }
        guard let operation = prepared.1 else { throw LocalMediaError.invalidResponse }
        do {
            let result = try operation.wait()
            let bytes: Data? = try lock.withLock {
                guard pending === operation, !revoked, authorization(), clock.now < deadline else {
                    throw LocalMediaError.revoked
                }
                pending = nil
                total = result.total
                validator = result.validator
                cacheOffset = operation.offset
                cache = result.bytes
                filledForBlock = false
                guard offset - cacheOffset < UInt64(cache.count) else {
                    // A server may cap a successful 206 before the byte we
                    // skipped to. Drop the window and request that byte
                    // directly. An exact-start response always contains it.
                    discardAhead()
                    return nil
                }
                return try cachedBytes(offset: offset, count: count)
            }
            operation.probe?.finish(body: .init(result.bytes.count))
            if let bytes { return bytes }
            return try read(offset: offset, count: count)
        } catch {
            lock.withLock {
                if pending === operation { pending = nil; discardAhead() }
            }
            operation.probe?.finish((error as? LocalMediaError) == .revoked ? .cancelled : .failed)
            throw error
        }
    }
}

/// URLSession keeps its delegate alive until invalidation. Neither the
/// delegate nor its operations retain the source. Never call the source while
/// holding the dispatch table or response lock.
private final class MediaRangeDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var reads: [Int: MediaRangeRequest] = [:]

    func register(_ read: MediaRangeRequest, for task: URLSessionTask) {
        lock.withLock { reads[task.taskIdentifier] = read }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping @Sendable (URLSession.ResponseDisposition) -> Void) {
        let read = lock.withLock { reads[dataTask.taskIdentifier] }
        completionHandler(read?.accept(response) == true ? .allow : .cancel)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        let read = lock.withLock { reads[dataTask.taskIdentifier] }
        read?.append(data)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        let read = lock.withLock { reads.removeValue(forKey: task.taskIdentifier) }
        read?.complete(failed: error != nil)
    }
}

private final class MediaRangeRequest: @unchecked Sendable {
    struct Result { let bytes: Data; let total: UInt64; let validator: String? }
    private let lock = NSLock()
    private let done = DispatchSemaphore(value: 0)
    private let request: URLRequest
    let offset: UInt64
    var end: UInt64 { offset + UInt64(limit) }
    private let limit: Int
    private let expectedTotal: UInt64?
    private let validator: String?
    private var bytes = Data()
    private var total: UInt64?
    private var responseValidator: String?
    private var expectedBytes: Int?
    private var failure: Error?
    private var finished = false
    var inFlight: Bool { lock.withLock { !finished } }
    private let task: URLSessionDataTask
    let probe: PlaybackDiagnostics.Span?
    private weak var owner: ScopedMediaByteSource?
    init(request: URLRequest, task: URLSessionDataTask, offset: UInt64, limit: Int, expectedTotal: UInt64?, validator: String?,
         owner: ScopedMediaByteSource, probe: PlaybackDiagnostics.Span?) {
        self.task = task
        self.owner = owner
        self.probe = probe
        self.request = request; self.offset = offset; self.limit = limit
        self.expectedTotal = expectedTotal; self.validator = validator
    }
    func wait() throws -> Result {
        if done.wait(timeout: .now() + request.timeoutInterval) == .timedOut { cancel(because: .unreachable) }
        return try lock.withLock {
            if let failure { throw failure }
            // A body shorter than its range: the answer was cut off.
            guard let total, expectedBytes == bytes.count else { throw LocalMediaError.unreachable }
            return Result(bytes: bytes, total: total, validator: responseValidator)
        }
    }
    /// Ends the request: `.revoked` when the source is invalidated, and
    /// `.unreachable` when the answer did not arrive or was not the range asked.
    func cancel(because reason: LocalMediaError = .revoked) {
        let cancel = lock.withLock {
            guard !finished else { return false }
            finished = true
            failure = reason
            bytes = Data()
            done.signal()
            return true
        }
        if cancel { task.cancel() }
    }
    func accept(_ response: URLResponse) -> Bool {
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
            let tag = http.value(forHTTPHeaderField: "ETag").flatMap { field -> String? in
                guard field.utf8.count >= 2, field.first == "\"", field.last == "\"",
                      !field.dropFirst().dropLast().contains("\"") else { return nil }
                return field
            }
            guard validator.map({ $0 == tag }) ?? true else { return false }
            total = size; responseValidator = tag; expectedBytes = Int(last - first + 1)
            bytes.reserveCapacity(Int(last - first + 1))
            return true
        }
        if allowed, let probe, owner?.mayReport(self) == true { probe.mark(.rangeHeaders) }
        return allowed
    }
    func append(_ data: Data) {
        let first = lock.withLock { () -> Bool? in
            guard !finished, let expectedBytes, data.count <= expectedBytes - bytes.count else { return nil }
            let first = bytes.isEmpty && !data.isEmpty
            bytes.append(data)
            return first
        }
        guard let first else { cancel(because: .unreachable); return }
        if first, let probe, owner?.mayReport(self) == true { probe.mark(.firstMediaData) }
    }
    func complete(failed: Bool) {
        lock.withLock {
            guard !finished else { return }
            finished = true
            // Never expose URLSession errors containing credential-bearing URLs.
            // No answer, a dropped connection, a timeout, and an answer refused
            // above (an error status, a redirect, a changed object) all mean
            // the bytes could not be read; they say nothing about the file.
            if failed { failure = LocalMediaError.unreachable; bytes.removeAll() }
            done.signal()
        }
    }
}
