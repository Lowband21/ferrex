// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import UIKit

/// Native app-state signals for the shared connection/access rules, with the
/// Android phone's behaviour: leaving the active state (Control Center, the
/// notification shade, a system alert, the app switcher), entering the
/// background and locking the device withdraw nothing. The owner decides what
/// the background releases: playing media keeps playing, a paused item is
/// released after a grace, and a suspended process is recovered on return.
/// The sink maps `.resumed` to `ConnectionEvent.resumed`. No iOS background
/// schedule is represented as a reception guarantee.
@MainActor
public final class ApplicationLifecycle {
    public enum Event: Sendable {
        /// The app became active again; `sleptUS` is device suspend since it
        /// last resigned (0 when it only went inactive or backgrounded).
        case resumed(sample: HostClockSample, sleptUS: UInt64)
        /// The app entered the background. Nothing was withdrawn.
        case backgrounded
        /// The device locked: protected files and when-unlocked Keychain items
        /// become unreadable. Nothing was withdrawn; playback continues.
        case protectedDataUnavailable
        case protectedDataAvailable
    }
    private let sink: @MainActor (Event) -> Void
    private let revoke: @MainActor () -> Void
    private let observers = NativeNotificationSubscriptions()
    private var previous: HostClockSample?
    private var active = false
    private var receptionDeadlineUS: UInt64?
    /// This phone receives remote commands only while it is active and its
    /// reception lease is verified (Android advertises output only while
    /// visible). Resigning ends it until a new lease is set.
    public var remoteReceptionAvailable: Bool {
        guard active, let deadline = receptionDeadlineUS else { return false }
        return HostClock.sample().continuousUS < deadline
    }

    /// `revoke` runs only when this adapter stops; it must synchronously stop
    /// bridge/media and remove visible authority. App state changes never call
    /// it. Availability must also be reflected on the server with its existing
    /// bounded presence lease; the last background request may never complete.
    public init(revoke: @escaping @MainActor () -> Void,
                sink: @escaping @MainActor (Event) -> Void) {
        self.revoke = revoke
        self.sink = sink
    }

    public func start() {
        stop()
        observe(UIApplication.didBecomeActiveNotification) { $0.resume() }
        observe(UIApplication.willResignActiveNotification) { $0.resign() }
        observe(UIApplication.didEnterBackgroundNotification) { host in
            host.resign()
            host.sink(.backgrounded)
        }
        observe(UIApplication.protectedDataWillBecomeUnavailableNotification) {
            $0.receptionDeadlineUS = nil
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
    /// Inactive or backgrounded: remote reception ends until a new verified
    /// lease. Nothing else is withdrawn.
    private func resign() {
        guard active else { return }
        active = false
        previous = HostClock.sample()
        receptionDeadlineUS = nil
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
