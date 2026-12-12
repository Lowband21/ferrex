#if os(iOS)
import Foundation

/// The generation is checked again by the owner immediately before using
/// send(_:). Only the stable partition goes to storage.
struct WriteBinding: Hashable, Sendable {
    let scope: WriteScope
    let generation: NativeSessionGeneration
    let loginGeneration: UUID?

    init(scope: WriteScope, generation: NativeSessionGeneration, loginGeneration: UUID? = nil) {
        self.scope = scope
        self.generation = generation
        self.loginGeneration = loginGeneration
    }
}

/// One drain per live owner. New work can be admitted while the current
/// operation waits on the network. Waking during an empty read cannot lose
/// that notification. A retired drain cannot publish or start another send.
@MainActor
final class JournalPump {
    typealias Send = @MainActor (NativeRequest, WriteBinding) async throws -> NativeResponse

    let replay: JournalReplay
    private let send: Send
    private(set) var binding: WriteBinding?
    var didSettle: ((JournalRecord, WriteBinding) -> Void)?
    var didDefer: ((JournalRecord, WriteBinding) -> Void)?
    var storageFailed: (() -> Void)?
    private var drain: Task<Void, Never>?
    private var timer: Task<Void, Never>?
    private var generation = UUID()
    private var requested = false
    private var paused = false
    private var permission = UUID()
    private var explicit: JournalAttempt?
    private struct Waiter {
        let operation: UUID
        let continuation: CheckedContinuation<Void, Never>
    }
    private var waiters: [UUID: Waiter] = [:]

    init(replay: JournalReplay, send: @escaping Send) {
        self.replay = replay
        self.send = send
    }

    func bind(_ next: WriteBinding?) {
        if binding == next {
            if paused { paused = false; wake() }
            return
        }
        paused = false
        generation = UUID()
        finishWaiters()
        explicit = nil
        timer?.cancel()
        drain?.cancel()
        timer = nil
        drain = nil
        binding = next
        wake()
    }

    /// The session's request seam owns token rotation and access checks.
    /// Let a request that caused a recheck finish under the same generation
    /// so a refusal can record its backoff before dispatch resumes.
    func pause() {
        if !paused { permission = UUID() }
        paused = true
        finishWaiters()
        explicit = nil
        timer?.cancel()
        timer = nil
    }

    func wake() {
        guard let binding, !paused else { return }
        requested = true
        timer?.cancel()
        timer = nil
        guard drain == nil else { return }
        let generation = generation
        drain = Task { @MainActor [weak self] in
            await self?.run(binding, generation: generation)
        }
    }

    /// An explicit resolution gets one turn on the same serial drain.
    /// Drop the authorization on a pause, replacement or restart. Never
    /// encode it in the record, where automatic replay could repeat it.
    func perform(_ action: JournalAttempt, for expected: WriteBinding) async throws {
        guard !paused, binding == expected, action.scope == expected.scope else { throw NativeRequestError.stale }
        guard explicit == nil else { throw JournalError.busy }
        explicit = action
        wake()
        await attempted(action.record.operation.id)
    }

    /// Producers can report pending without tying the page to a hung send
    /// or a backlog on another stream. Timing out abandons only the waiter.
    func attempted(_ operation: UUID, timeout: Duration = .seconds(2)) async {
        guard drain != nil, !paused, !Task.isCancelled else { return }
        let id = UUID()
        let timer = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: timeout) } catch { return }
            self?.finishWaiter(id)
        }
        defer { timer.cancel() }
        await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                waiters[id] = Waiter(operation: operation, continuation: continuation)
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finishWaiter(id) }
        }
    }

    private func finishWaiter(_ id: UUID) {
        waiters.removeValue(forKey: id)?.continuation.resume()
    }

    private func finishWaiters(for operation: UUID? = nil) {
        for (id, waiter) in waiters where operation == nil || operation == waiter.operation {
            finishWaiter(id)
        }
    }

    /// Wait for eligible work only. An outage or a deferred retry must not
    /// make a closing player wait for the network to come back.
    func drained() async {
        let current = generation
        while current == generation, let task = drain { await task.value }
    }

    private func run(_ binding: WriteBinding, generation: UUID) async {
        defer {
            if self.generation == generation {
                drain = nil
                finishWaiters()
            }
        }
        while self.generation == generation, !Task.isCancelled, !paused {
            requested = false
            let permit = permission
            do {
                let step: JournalStep
                if let action = explicit {
                    explicit = nil
                    step = try await replay.explicit(action, in: binding.scope)
                } else {
                    step = try await replay.next(in: binding.scope, now: Date())
                }
                guard self.generation == generation, !Task.isCancelled else { return }
                switch step {
                case .idle(let due):
                    guard !paused else { return }
                    if requested { continue }
                    if let due { schedule(due) }
                    return
                case .settled(let record):
                    didSettle?(record, binding)
                    finishWaiters(for: record.operation.id)
                case .dispatch(let attempt):
                    // A pause can begin and end while preparation awaits
                    // SQLite. A one-shot resolution must not survive it.
                    let allowed = !paused && permit == permission
                    let response = allowed ? try? await send(attempt.exchange.request, binding) : nil
                    guard self.generation == generation, !Task.isCancelled else { return }
                    let record = try await replay.complete(attempt, response: response, now: Date())
                    guard self.generation == generation, !Task.isCancelled else { return }
                    if record.status.settled {
                        didSettle?(record, binding)
                    } else if record.retryAt != nil,
                              attempt.record.failures == 0 || attempt.record.status != record.status {
                        // Report the first delay and a changed outcome, never
                        // every identical retry while a server is offline.
                        didDefer?(record, binding)
                    }
                    if record.status.settled || record.retryAt != nil { finishWaiters(for: record.operation.id) }
                }
            } catch JournalError.superseded {
                continue
            } catch {
                guard self.generation == generation, !Task.isCancelled else { return }
                explicit = nil
                storageFailed?()
                schedule(Date().addingTimeInterval(30))
                return
            }
        }
    }

    private func schedule(_ date: Date) {
        timer?.cancel()
        timer = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(max(0, date.timeIntervalSinceNow))) }
            catch { return }
            self?.wake()
        }
    }
}
#endif
