import Foundation

// The pipeline's demand plumbing. Artwork is asked for by slots on screen:
// SwiftUI cancels a slot's task when it leaves the screen (or its key or size
// changes), and that cancellation must reach the network unless another slot
// still waits for the same work. `await task.value` neither propagates nor
// honours cancellation, so waiters are counted here instead.

/// Work shared by everyone waiting on the same key: it starts with the first
/// waiter, every waiter gets its value, and it is cancelled when the last
/// waiter leaves. A waiter that leaves gets nil at once.
@MainActor
final class ArtworkSharedWork<Key: Hashable & Sendable, Value: Sendable> {
    private final class Job {
        let id: UInt64
        var task: Task<Void, Never>?
        var waiters: [UInt64: CheckedContinuation<Value?, Never>] = [:]

        init(id: UInt64) {
            self.id = id
        }
    }

    private var jobs: [Key: Job] = [:]
    private var serial: UInt64 = 0

    /// Keys with work running (tests).
    var runningCount: Int { jobs.count }

    /// `work`'s value for `key`, shared with every other caller waiting on the
    /// same key; nil when this caller was cancelled or `cancelAll()` ran.
    func value(for key: Key, work: @escaping @MainActor @Sendable () async -> Value) async -> Value? {
        serial &+= 1
        let waiter = serial
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Value?, Never>) in
                guard !Task.isCancelled else {
                    continuation.resume(returning: nil)
                    return
                }
                if let job = jobs[key] {
                    job.waiters[waiter] = continuation
                    return
                }
                serial &+= 1
                let job = Job(id: serial)
                job.waiters[waiter] = continuation
                jobs[key] = job
                let id = job.id
                job.task = Task { [weak self] in
                    let value = await work()
                    self?.finish(key, id: id, value)
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.leave(key, waiter: waiter) }
        }
    }

    /// Cancels every job; their waiters get nil.
    func cancelAll() {
        let running = jobs
        jobs = [:]
        for job in running.values {
            job.task?.cancel()
            for continuation in job.waiters.values { continuation.resume(returning: nil) }
        }
    }

    private func leave(_ key: Key, waiter: UInt64) {
        guard let job = jobs[key], let continuation = job.waiters.removeValue(forKey: waiter) else { return }
        continuation.resume(returning: nil)
        if job.waiters.isEmpty {
            job.task?.cancel()
            jobs[key] = nil
        }
    }

    private func finish(_ key: Key, id: UInt64, _ value: Value) {
        guard let job = jobs[key], job.id == id else { return }
        jobs[key] = nil
        for continuation in job.waiters.values { continuation.resume(returning: value) }
    }
}

/// At most `limit` operations at once, first come first served. A caller
/// cancelled while it waits leaves the queue without taking a slot.
@MainActor
final class ArtworkGate {
    let limit: Int
    private(set) var running = 0
    private var queue: [(id: UInt64, continuation: CheckedContinuation<Bool, Never>)] = []
    private var serial: UInt64 = 0

    init(limit: Int) {
        self.limit = max(limit, 1)
    }

    var waitingCount: Int { queue.count }

    /// Takes a slot, waiting for one if needed: true once taken (pair it with
    /// `leave()`), false when cancelled first (no slot was taken).
    func enter() async -> Bool {
        if Task.isCancelled { return false }
        if running < limit && queue.isEmpty {
            running += 1
            return true
        }
        serial &+= 1
        let id = serial
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                guard !Task.isCancelled else {
                    continuation.resume(returning: false)
                    return
                }
                queue.append((id: id, continuation: continuation))
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.abandon(id) }
        }
    }

    /// Gives a slot back: to the longest waiter, else to the pool.
    func leave() {
        if queue.isEmpty {
            running = max(running - 1, 0)
        } else {
            queue.removeFirst().continuation.resume(returning: true)
        }
    }

    private func abandon(_ id: UInt64) {
        guard let index = queue.firstIndex(where: { $0.id == id }) else { return }
        queue.remove(at: index).continuation.resume(returning: false)
    }
}

/// The manifest status of one key, or why the manifest could not be read.
typealias ArtworkManifestAnswer = Result<ArtworkManifestStatus, ArtworkFailure>

/// Collects the keys slots ask for within `window` into one manifest request
/// of at most `ArtworkWire.batchLimit` keys (a screenful of cards asks once).
///
/// - Unsized keys and sized backdrops go in separate requests (the manifest's
///   FlatBuffers and JSON legs), so a failure of one leg never fails the
///   other's keys.
/// - A key whose every waiter left before its request was sent is not sent.
/// - A request in flight is not cancelled when its waiters leave: it is one
///   small answer for many keys, and `deliver` hears every status it brings,
///   so the pipeline remembers them for when the card comes back.
/// - `cancelAll()` drops everything; answers to requests sent before it are ignored.
@MainActor
final class ArtworkManifestBatcher {
    typealias Fetch = @MainActor @Sendable ([ArtworkKey]) async throws -> Result<[ArtworkKey: ArtworkManifestStatus], ArtworkFailure>
    typealias Deliver = @MainActor @Sendable (ArtworkKey, ArtworkManifestStatus) -> Void

    private let fetch: Fetch
    private let deliver: Deliver
    private let window: Duration
    private var waiters: [ArtworkKey: [UInt64: CheckedContinuation<ArtworkManifestAnswer?, Never>]] = [:]
    /// Keys waiting for the next request, in the order first asked.
    private var queued: [ArtworkKey] = []
    private var inFlight: Set<ArtworkKey> = []
    private var flush: Task<Void, Never>?
    private var flights: [UInt64: Task<Void, Never>] = [:]
    private var generation: UInt64 = 0
    private var serial: UInt64 = 0

    init(window: Duration, fetch: @escaping Fetch, deliver: @escaping Deliver) {
        self.window = window
        self.fetch = fetch
        self.deliver = deliver
    }

    /// Requests sent so far that have not answered (tests).
    var flightCount: Int { flights.count }
    var queuedKeys: [ArtworkKey] { queued }

    /// `key`'s status from the next manifest request (or the one in flight
    /// that already names it); nil when cancelled or `cancelAll()` ran.
    func status(of key: ArtworkKey) async -> ArtworkManifestAnswer? {
        serial &+= 1
        let waiter = serial
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<ArtworkManifestAnswer?, Never>) in
                guard !Task.isCancelled else {
                    continuation.resume(returning: nil)
                    return
                }
                waiters[key, default: [:]][waiter] = continuation
                if !inFlight.contains(key), !queued.contains(key) {
                    queued.append(key)
                    scheduleFlush()
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.leave(key, waiter: waiter) }
        }
    }

    func cancelAll() {
        generation &+= 1
        flush?.cancel()
        flush = nil
        for flight in flights.values { flight.cancel() }
        flights = [:]
        queued = []
        inFlight = []
        let pending = waiters
        waiters = [:]
        for continuations in pending.values {
            for continuation in continuations.values { continuation.resume(returning: nil) }
        }
    }

    private func leave(_ key: ArtworkKey, waiter: UInt64) {
        guard let continuation = waiters[key]?.removeValue(forKey: waiter) else { return }
        continuation.resume(returning: nil)
        if waiters[key]?.isEmpty == true {
            waiters[key] = nil
            queued.removeAll { $0 == key }
        }
    }

    private func scheduleFlush() {
        guard flush == nil else { return }
        let window = self.window
        flush = Task { [weak self] in
            if window > .zero { try? await Task.sleep(for: window) } else { await Task.yield() }
            guard !Task.isCancelled else { return }
            self?.sendQueued()
        }
    }

    /// Sends the queued keys, a batch of one leg at a time.
    private func sendQueued() {
        flush = nil
        let legs = [queued.filter { $0.backdropSize == nil }, queued.filter { $0.backdropSize != nil }]
        queued = []
        for leg in legs {
            for start in stride(from: 0, to: leg.count, by: ArtworkWire.batchLimit) {
                send(Array(leg[start..<min(start + ArtworkWire.batchLimit, leg.count)]))
            }
        }
    }

    private func send(_ batch: [ArtworkKey]) {
        inFlight.formUnion(batch)
        serial &+= 1
        let flight = serial
        let generation = self.generation
        let fetch = self.fetch
        flights[flight] = Task { [weak self] in
            let result: Result<[ArtworkKey: ArtworkManifestStatus], ArtworkFailure>?
            do { result = try await fetch(batch) } catch { result = nil }
            self?.answer(batch, with: result, flight: flight, generation: generation)
        }
    }

    private func answer(_ batch: [ArtworkKey], with result: Result<[ArtworkKey: ArtworkManifestStatus], ArtworkFailure>?,
                        flight: UInt64, generation: UInt64) {
        guard generation == self.generation else { return }
        flights[flight] = nil
        for key in batch {
            inFlight.remove(key)
            let answer: ArtworkManifestAnswer? = switch result {
            case .success(let statuses)?:
                .success(statuses[key] ?? .failed(reason: "Image manifest did not include \(key.category.rawValue) \(key.iid)"))
            case .failure(let failure)?: .failure(failure)
            case nil: nil
            }
            if case .success(let status)? = answer { deliver(key, status) }
            let continuations = waiters.removeValue(forKey: key) ?? [:]
            for continuation in continuations.values { continuation.resume(returning: answer) }
        }
    }
}
