// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import UIKit

/// Native signals for the existing shared connection/access rules. The sink
/// maps resumed to ConnectionEvent.resumed and retries on path/data availability.
/// No iOS background schedule is represented as a reception guarantee.
@MainActor
public final class ApplicationLifecycle {
    public enum Event: Sendable {
        case resumed(sample: HostClockSample, sleptUS: UInt64)
        case backgrounded
        case protectedDataUnavailable
        case protectedDataAvailable
    }
    private let sink: @MainActor (Event) -> Void
    private let revoke: @MainActor () -> Void
    private let observers = NativeNotificationSubscriptions()
    private var previous: HostClockSample?
    private var active = false
    private var receptionDeadlineUS: UInt64?
    public var remoteReceptionAvailable: Bool {
        guard active, let deadline = receptionDeadlineUS else { return false }
        return HostClock.sample().continuousUS < deadline
    }

    /// revoke must synchronously stop bridge/media and remove visible authority.
    /// Availability must also be reflected on the server with its existing
    /// bounded presence lease; the last background request may never complete.
    public init(revoke: @escaping @MainActor () -> Void,
                sink: @escaping @MainActor (Event) -> Void) {
        self.revoke = revoke
        self.sink = sink
    }

    public func start() {
        stop()
        observe(UIApplication.didBecomeActiveNotification) { $0.resume() }
        observe(UIApplication.willResignActiveNotification) { $0.suspend() }
        observe(UIApplication.didEnterBackgroundNotification) { $0.suspend() }
        observe(UIApplication.protectedDataWillBecomeUnavailableNotification) {
            $0.receptionDeadlineUS = nil
            $0.revoke()
            $0.sink(.protectedDataUnavailable)
        }
        observe(UIApplication.protectedDataDidBecomeAvailableNotification) {
            $0.sink(.protectedDataAvailable)
        }
        // Scene notifications matter in multi-window apps; only the application's
        // aggregate active state permits reception. Resigning the last scene is
        // also covered by UIApplication.willResignActive.
        observe(UIScene.didActivateNotification) { host in
            if UIApplication.shared.applicationState == .active { host.resume() }
        }
        if UIApplication.shared.applicationState == .active { resume() }
    }

    private func observe(_ name: Notification.Name,
                         action: @escaping @MainActor (ApplicationLifecycle) -> Void) {
        observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                if let self { action(self) }
            }
        })
    }
    private func resume() {
        guard !active else { return }
        active = true
        let sample = HostClock.sample()
        let slept = previous.map { sample.suspendedUS(since: $0) } ?? 0
        previous = sample
        // Receipt remains false until transport + shared authority are verified.
        receptionDeadlineUS = nil
        sink(.resumed(sample: sample, sleptUS: slept))
    }
    private func suspend() {
        guard active else { return }
        active = false
        previous = HostClock.sample()
        receptionDeadlineUS = nil
        revoke()
        sink(.backgrounded)
    }
    /// Bound this by both shared content access and confirmed remote presence.
    /// A delayed/suspended timer cannot leave the getter advertising old access.
    public func setVerifiedReceptionLease(validUntilContinuousUS: UInt64?) {
        receptionDeadlineUS = active ? validUntilContinuousUS : nil
    }
    public func stop() {
        observers.cancel()
        active = false
        receptionDeadlineUS = nil
        revoke()
    }
}
#endif
