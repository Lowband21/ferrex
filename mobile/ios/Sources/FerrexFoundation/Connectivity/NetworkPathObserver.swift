// Native platform validation is required; Linux host checks do not execute this adapter.
#if os(iOS)
import Foundation
import Network

/// A path is a retry hint, never proof of server reachability/content access,
/// and never a reason to tear a session down: the route keeps its address and
/// its requests wait for connectivity, as Android treats a network change.
/// Local-network denial is reported only when the OS supplies that reason; a
/// general path monitor cannot query the user's Local Network permission.
@MainActor
public final class NetworkPathObserver {
    public enum Change: Sendable { case changed, localNetworkDenied, unavailable }
    private var monitor: NWPathMonitor?
    private var generation = UUID()
    private let changed: @MainActor (Change) -> Void

    public init(changed: @escaping @MainActor (Change) -> Void) { self.changed = changed }
    public func start() {
        stop()
        let attempt = generation
        let next = NWPathMonitor()
        monitor = next
        next.pathUpdateHandler = { [weak self] path in
            let change: Change = path.status == .satisfied ? .changed :
                (path.unsatisfiedReason == .localNetworkDenied ? .localNetworkDenied : .unavailable)
            Task { @MainActor [weak self] in
                guard let self, self.generation == attempt else { return }
                self.changed(change)
            }
        }
        next.start(queue: DispatchQueue(label: "ferrex.network-path"))
    }
    public func stop() {
        generation = UUID()
        monitor?.cancel()
        monitor = nil
    }
}
#endif
