import Foundation

/// NotificationCenter removal is thread-safe. A separate lifetime object avoids
/// accessing non-Sendable observer tokens from a MainActor class's deinitializer.
final class NativeNotificationSubscriptions: @unchecked Sendable {
    private let lock = NSLock()
    private var tokens: [NSObjectProtocol] = []
    func append(_ token: NSObjectProtocol) {
        lock.lock()
        tokens.append(token)
        lock.unlock()
    }
    func cancel() {
        lock.lock()
        let removed = tokens
        tokens.removeAll()
        lock.unlock()
        for token in removed { NotificationCenter.default.removeObserver(token) }
    }
    deinit { cancel() }
}
