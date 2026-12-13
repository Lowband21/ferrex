import FerrexConnectFfi

/// The receipt store and scheduler belong to the durable owner. Opening
/// this page only inspects persisted library-owned running jobs. A control
/// request is a one-shot action followed by an independent status read.
extension AdministrationContext {
    private func scanClient(library: String) async throws -> ScanClientHandle {
        try await read(api.scanCapabilities(library: library)) { api, a in
            try api.scans(library: library, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func activeRuns(library: String) async throws -> [ScanRun] {
        let client = try await scanClient(library: library)
        let rows = try await read(client.active()) { _, a in
            try client.decodeActive(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        try await recheck()
        return rows
    }

    /// Correlate an accepted or ambiguous start using the same operation.
    /// Null is unknown. Never attach an unrelated history entry.
    func resolveScanStart(library: String, operation: String, prior: ScanAdmission?) async throws -> ScanObservation? {
        let client = try await scanClient(library: library)
        let result = try await read(client.command(operation: operation)) { _, a in
            try client.decodeCommand(operation: operation, prior: prior, status: a.status,
                                     retryAfter: a.retryAfter, body: a.body)
        }
        try await recheck()
        return result
    }

    private func observation(_ run: ScanRun, client: ScanClientHandle) async throws -> ScanRun {
        let latest = try await read(client.lookup(scan: run.id)) { _, a in
            try client.decodeLookup(scan: run.id, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        guard let latest, latest.kind == run.kind, latest.correlation == run.correlation, latest.sequence >= run.sequence else {
            throw FeatureRequestError.Stale
        }
        return latest
    }

    func control(_ run: ScanRun, action: ScanControl) async throws -> ScanRun {
        let client = try await scanClient(library: run.library)
        let current = try await observation(run, client: client)
        guard current.phase == run.phase else { throw FeatureRequestError.Stale }
        let request = try client.control(run: current, action: action)
        try await recheck()
        try await account.change(request) { _, a in
            try client.controlled(run: current, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        guard let confirmed = try? await observation(current, client: client) else { throw AccountPageError.uncertain }
        try await recheck()
        return confirmed
    }
}

extension ScanPhase {
    var label: String {
        switch self {
        case .pending: "Pending"
        case .running: "Running"
        case .paused: "Paused"
        case .completed: "Completed"
        case .failed: "Failed"
        case .canceled: "Canceled"
        }
    }
}
