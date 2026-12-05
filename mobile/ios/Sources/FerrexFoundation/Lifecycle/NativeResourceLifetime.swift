import Foundation

/// A synchronous resource fence, not a content-authority grant. Only the native
/// owner creates this after the shared controller has verified its authority.
/// Actors and queued callbacks may retain it, but cannot revive a revoked lease.
public final class NativeResourceLifetime: @unchecked Sendable {
    private let lock = NSLock()
    private var live = true
    private var deadline: UInt64
    private let now: @Sendable () -> UInt64

    init(until deadline: UInt64, now: @escaping @Sendable () -> UInt64) {
        self.deadline = deadline
        self.now = now
    }
    public var isCurrent: Bool {
        lock.lock(); defer { lock.unlock() }
        guard live, now() < deadline else { live = false; return false }
        return true
    }
    public func requireCurrent() throws {
        guard isCurrent else { throw PlaybackTransportError.staleAuthority }
    }
    @discardableResult
    func extend(until deadline: UInt64) -> Bool {
        lock.lock(); defer { lock.unlock() }
        let instant = now()
        guard live, instant < self.deadline, instant < deadline else { live = false; return false }
        self.deadline = deadline
        return true
    }
    func revoke() {
        lock.lock(); defer { lock.unlock() }
        live = false
    }
}

/// Ordering for every native resource that shares one verified session. Engine
/// implementations register synchronous invalidation; async cleanup is never
/// what makes old capabilities unusable. This contains no playback decisions.
@MainActor
public final class NativeAuthorityBoundary {
    private var lifetime: NativeResourceLifetime?
    private var revoking = false
    private let invalidateTransport: @MainActor () -> Void
    private let clearMedia: @MainActor () -> Void
    private let retireRoute: @MainActor () -> Void

    public init(invalidateTransport: @escaping @MainActor () -> Void,
                clearMedia: @escaping @MainActor () -> Void,
                retireRoute: @escaping @MainActor () -> Void) {
        self.invalidateTransport = invalidateTransport
        self.clearMedia = clearMedia
        self.retireRoute = retireRoute
    }
    /// Internal: the composition owner supplies the shared grant's conservative
    /// deadline. Exposing this to UI would permit bypassing access verification.
    func bind(until deadline: UInt64, now: @escaping @Sendable () -> UInt64) -> NativeResourceLifetime {
        revoke(retireConnection: false)
        let next = NativeResourceLifetime(until: deadline, now: now)
        lifetime = next
        return next
    }
    public func revoke(retireConnection: Bool = true) {
        guard !revoking else { return }
        revoking = true
        defer { revoking = false }
        lifetime?.revoke()
        lifetime = nil
        invalidateTransport()
        clearMedia()
        if retireConnection { retireRoute() }
    }
}
