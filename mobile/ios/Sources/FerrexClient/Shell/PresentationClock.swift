import FerrexFoundation
import FerrexPresentationCore

/// Host time for stepping shared Rust controllers. Tests inject a fixed clock.
public protocol PresentationClock: Sendable {
    func now() -> Now
}

/// `Now` from the suspend-inclusive Mach clock (`mach_continuous_time`) and
/// wall time, as every native controller host reads it.
public struct HostPresentationClock: PresentationClock {
    public init() {}

    public func now() -> Now {
        let sample = HostClock.sample()
        return Now(monoUs: sample.continuousUS, unixMs: sample.unixMS)
    }
}
