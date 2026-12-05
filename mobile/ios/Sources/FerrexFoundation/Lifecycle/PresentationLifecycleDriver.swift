// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// Feeds native time/events into the existing shared controller. It neither
/// mints Authority nor implements a parallel connection/access state machine.
@MainActor
public final class PresentationLifecycleDriver {
    private let handle = ConnectionLifecycleHandle()
    private let receive: @MainActor (ConnectionLifecycleStep) -> Void
    private let invalidateNative: @MainActor () -> Void
    private var timer: Timer?
    private var timerID = UUID()
    private var foreground = false

    public init(invalidateNative: @escaping @MainActor () -> Void,
                receive: @escaping @MainActor (ConnectionLifecycleStep) -> Void) {
        self.invalidateNative = invalidateNative
        self.receive = receive
    }

    /// Deliver native effect completions unchanged, including their shared OpId.
    /// Rust rejects stale results. Persist effects must finish durably before a
    /// host reports success; failed writes must surface instead of being ignored.
    public func send(_ event: ConnectionEvent) {
        let clock = HostClock.sample()
        let step = handle.step(event: event, now: Now(monoUs: clock.continuousUS, unixMs: clock.unixMS))
        arm(step.wakeAtUs)
        receive(step)
        // An already-running effect can complete after resign-active. Its shared
        // result is retained, but native transport/media/cache stay unavailable.
        if !foreground { invalidateNative() }
    }

    public func lifecycle(_ event: ApplicationLifecycle.Event) {
        switch event {
        case .resumed(let sample, let sleptUS):
            foreground = true
            let step = handle.step(event: .resumed(sleptUs: sleptUS),
                                   now: Now(monoUs: sample.continuousUS, unixMs: sample.unixMS))
            arm(step.wakeAtUs)
            receive(step)
        case .backgrounded, .protectedDataUnavailable:
            foreground = false
            arm(nil)
            invalidateNative()
        case .protectedDataAvailable:
            // Availability permits retrying Keychain reads; it does not validate
            // stored credentials or permit network/media activity by itself.
            break
        }
    }

    /// A path update is a hint: nothing native is withdrawn. A usable path
    /// resets the lifecycle's backoff and recovers an outage at once; a lost
    /// one shows up as an outage only when a request actually goes unanswered.
    public func network(_ change: NetworkPathObserver.Change) {
        if foreground, case .changed = change { send(.networkAvailable) }
    }

    private func arm(_ deadline: UInt64?) {
        timer?.invalidate()
        timer = nil
        timerID = UUID()
        guard foreground, let deadline else { return }
        let id = timerID
        let now = HostClock.sample().continuousUS
        let delay = deadline > now ? Double(deadline - now) / 1_000_000 : 0
        timer = Timer.scheduledTimer(withTimeInterval: max(delay, 0.001), repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.foreground, self.timerID == id else { return }
                self.send(.tick)
            }
        }
    }
    public func stop() {
        foreground = false
        arm(nil)
        invalidateNative()
    }
}
#endif
