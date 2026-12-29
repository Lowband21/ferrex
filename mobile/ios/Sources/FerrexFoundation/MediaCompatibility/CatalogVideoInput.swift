import Foundation

/// Seekable adapter for a single checked catalog resource. Network policy and
/// decryption stay in the caller. VLC only sees a bounded InputStream.
public final class CatalogVideoInput: MediaByteSource, @unchecked Sendable {
    private let gate = NSCondition()
    private let length: Int64
    private let fetch: @MainActor @Sendable (Int64, Int64) async throws -> Data
    private var active = true
    private var fetching: Task<Void, Never>?
    private var cache: (offset: Int64, data: Data)?
    private var failure: LocalMediaError?

    public init(length: Int64, fetch: @escaping @MainActor @Sendable (Int64, Int64) async throws -> Data) {
        self.length = length
        self.fetch = fetch
    }

    /// Closing the stream at EOF is normal. The playback owner separately
    /// revokes the decoder and bounds its lifetime on every renewal.
    public var failed: Bool { gate.withLock { failure != nil } }

    public func invalidate() {
        gate.lock()
        active = false
        let task = fetching
        fetching = nil
        cache = nil
        gate.broadcast()
        gate.unlock()
        task?.cancel()
    }

    private func receive(_ block: Data?, at start: Int64, count: Int64) {
        gate.withLock {
            guard active else { return }
            fetching = nil
            if let block, block.count == count {
                cache = (start, block)
            } else {
                failure = .unreachable
            }
            gate.broadcast()
        }
    }

    public func read(offset: UInt64, count: Int) throws -> Data {
        guard !Thread.isMainThread, count >= 0, length > 0, let position = Int64(exactly: offset)
        else { throw LocalMediaError.invalidRange }
        gate.lock()
        defer { gate.unlock() }
        let timeout = Date(timeIntervalSinceNow: 12)
        while active {
            if let failure { throw failure }
            guard count > 0, position < length else { return Data() }
            if let cache, position >= cache.offset, position - cache.offset < cache.data.count {
                let first = cache.data.startIndex + Int(position - cache.offset)
                let last = first + min(count, cache.data.endIndex - first)
                return cache.data.subdata(in: first..<last)
            }
            if fetching == nil {
                let size = min(length - position, 512 * 1024)
                fetching = Task { @MainActor [weak self, fetch] in
                    guard !Task.isCancelled else { return }
                    let bytes = try? await fetch(position, position + size - 1)
                    self?.receive(bytes, at: position, count: size)
                }
            }
            if !gate.wait(until: timeout) && active {
                failure = .timedOut
                gate.broadcast()
                throw LocalMediaError.timedOut
            }
        }
        throw LocalMediaError.revoked
    }
}
