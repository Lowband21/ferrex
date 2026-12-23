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
    /// What goes over the network may cost money: it is mobile data, of this phone or of the one it is connected to.
    var isExpensive = false
    /// Grows each time that the phone is on another network, or on its own again.
    private(set) var moves = 0
    private var place: String?

    public init(changed: @escaping @MainActor (Change) -> Void) { self.changed = changed }
    public func start() {
        stop()
        let attempt = generation
        let next = NWPathMonitor()
        monitor = next
        next.pathUpdateHandler = { [weak self] path in
            let change: Change = path.status == .satisfied ? .changed :
                (path.unsatisfiedReason == .localNetworkDenied ? .localNetworkDenied : .unavailable)
            let expensive = path.isExpensive
            // A VPN stays the same on every network below it.
            let place = path.status == .satisfied ? path.availableInterfaces.first { $0.type != .other }?.name ?? "" : nil
            Task { @MainActor [weak self] in
                guard let self, self.generation == attempt else { return }
                self.isExpensive = expensive
                if let place, place != self.place { self.moves += 1 }
                self.place = place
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
