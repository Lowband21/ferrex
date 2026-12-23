import Foundation

/// Reads run on the decoder's input thread. Implementations must bound each read,
/// support cancellation from any thread, and never return bytes after invalidation.
public protocol MediaByteSource: AnyObject, Sendable {
    func read(offset: UInt64, count: Int) throws -> Data
    func invalidate()
}

public enum LocalMediaError: Error, Equatable, Sendable {
    case revoked, invalidRange, invalidResponse, sourceChanged, timedOut, unavailableTrack, notSeekable
    /// The server could not be read: no answer, a timeout, or an answer that
    /// was not the requested range. Nothing about the file itself.
    case unreachable
    /// The server does not give what the viewer chose. Its sentence for them.
    case refused(String)
}

/// libVLC's documented InputStream API calls setProperty(.fileCurrentOffsetKey)
/// to seek. No network URL, cookie or account credential is passed to libVLC.
public final class SeekableMediaInputStream: InputStream {
    // Foundation Stream itself is deliberately non-Sendable. Only this bounded,
    // lock-protected reader is shared with the decoder; no run-loop/delegate
    // properties of Foundation Stream cross Swift concurrency boundaries.
    let reader: SeekableMediaReader
    public init(source: any MediaByteSource) {
        reader = SeekableMediaReader(source: source)
        super.init(data: Data())
    }
    public override var streamStatus: Stream.Status { reader.streamStatus }
    public override var streamError: Error? { reader.streamError }
    public override var hasBytesAvailable: Bool { reader.hasBytesAvailable }
    public override func open() { reader.open() }
    public override func close() { reader.close() }
    public override func read(_ buffer: UnsafeMutablePointer<UInt8>, maxLength len: Int) -> Int {
        reader.read(buffer, maxLength: len)
    }
    public override func getBuffer(_ buffer: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>,
                                   length len: UnsafeMutablePointer<Int>) -> Bool { false }
    #if canImport(ObjectiveC)
    // Darwin Foundation imports these Objective-C id values as Any. The
    // swift-corelibs API retains AnyObject on non-Objective-C platforms.
    public override func property(forKey key: Stream.PropertyKey) -> Any? { reader.property(forKey: key) }
    public override func setProperty(_ property: Any?, forKey key: Stream.PropertyKey) -> Bool {
        reader.setProperty(property, forKey: key)
    }
    #else
    public override func property(forKey key: Stream.PropertyKey) -> AnyObject? { reader.property(forKey: key) }
    public override func setProperty(_ property: AnyObject?, forKey key: Stream.PropertyKey) -> Bool {
        reader.setProperty(property, forKey: key)
    }
    #endif
}

final class SeekableMediaReader: @unchecked Sendable {
    private let source: any MediaByteSource
    private let lock = NSLock()
    private var position: UInt64 = 0
    private var status: Stream.Status = .notOpen
    private var failure: Error?
    init(source: any MediaByteSource) {
        self.source = source
    }
    var streamStatus: Stream.Status { lock.withLock { status } }
    var streamError: Error? { lock.withLock { failure } }
    var hasBytesAvailable: Bool { lock.withLock { status == .open } }
    func open() { lock.withLock { if status == .notOpen { status = .open } } }
    func close() {
        lock.withLock { status = .closed }
        source.invalidate()
    }
    func read(_ buffer: UnsafeMutablePointer<UInt8>, maxLength len: Int) -> Int {
        let state = lock.withLock { (status, position) }
        guard len >= 0 else { return -1 }
        if state.0 == .atEnd { return 0 }
        guard state.0 == .open else { return -1 }
        let start = state.1
        if len == 0 { return 0 }
        do {
            let bytes = try source.read(offset: start, count: min(len, 1024 * 1024))
            return lock.withLock {
                guard status == .open, position == start else { return -1 }
                guard bytes.count <= len, position <= UInt64.max - UInt64(bytes.count) else { failure = LocalMediaError.invalidResponse; status = .error; return -1 }
                bytes.copyBytes(to: buffer, count: bytes.count)
                position += UInt64(bytes.count)
                if bytes.isEmpty { status = .atEnd }
                return bytes.count
            }
        } catch {
            return lock.withLock {
                if status != .closed { failure = error; status = .error }
                return -1
            }
        }
    }
    func getBuffer(_ buffer: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>,
                                   length len: UnsafeMutablePointer<Int>) -> Bool { false }
    func property(forKey key: Stream.PropertyKey) -> AnyObject? {
        guard key == .fileCurrentOffsetKey else { return nil }
        return lock.withLock { NSNumber(value: position) }
    }
    func setProperty(_ property: Any?, forKey key: Stream.PropertyKey) -> Bool {
        guard key == .fileCurrentOffsetKey, let value = property as? NSNumber,
              value.doubleValue.isFinite, value.doubleValue >= 0,
              value.doubleValue.rounded(.towardZero) == value.doubleValue,
              value.doubleValue < Double(UInt64.max) else { return false }
        return lock.withLock {
            guard status == .open || status == .atEnd else { return false }
            position = value.uint64Value
            status = .open
            return true
        }
    }
}
