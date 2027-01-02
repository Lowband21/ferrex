#if os(iOS)
import Foundation
import Observation
import FerrexConnectFfi
import FerrexPresentationCore

/// The observable session surface for product screens. `NativeAuthorityOwner`
/// publishes into it after every lifecycle or native transition; it holds no
/// authority of its own, so reading it can never grant anything.
@MainActor
@Observable
public final class NativeSession {
    public internal(set) var state: NativeSessionState = .noServer(nil)
    /// The shared lifecycle's current view while one runs: Rust-owned status
    /// copy (`view.status`) and recovery actions (`view.actions`), which the app
    /// takes with `NativeAuthorityOwner.perform(_:)`.
    public internal(set) var view: ConnectionView?
    /// Settled manual writes and final playback samples, including recovery.
    public internal(set) var watchRevision: UInt64 = 0
    public internal(set) var writeIssue: NativeWriteIssue?
    /// Rises each time the server is back in this session, also after an
    /// outage too short to show in `state`. What it left unanswered can be
    /// read again then.
    public internal(set) var restorations: UInt64 = 0

    init() {}
}

/// The fence every product request and socket carries: the native operation
/// that owns the lifecycle driver, plus the authority Rust keeps controllers
/// bound to. A token refresh, re-verification, library scan, background,
/// lock, path change or route redial keeps it; a new login, sign-out, another
/// server or an access change replaces it.
struct NativeSessionGeneration: Hashable, Sendable {
    let operation: UUID
    let server: String
    let account: String
    let epoch: UInt64
}

/// In-flight product requests and sockets, retired as one when the generation
/// they were sent under stops being current.
@MainActor
final class NativeSessionTraffic {
    private var requests: [UUID: (generation: NativeSessionGeneration, cancel: @MainActor () -> Void)] = [:]
    private final class SocketEntry {
        let generation: NativeSessionGeneration
        weak var socket: NativeWebSocket?
        init(generation: NativeSessionGeneration, socket: NativeWebSocket) {
            self.generation = generation
            self.socket = socket
        }
    }
    private var sockets: [UUID: SocketEntry] = [:]
    private var waiters: [UUID: CheckedContinuation<Void, Never>] = [:]

    func track(_ id: UUID, generation: NativeSessionGeneration, cancel: @escaping @MainActor () -> Void) {
        requests[id] = (generation, cancel)
    }
    func finish(_ id: UUID) { requests[id] = nil }
    func track(socket: NativeWebSocket, generation: NativeSessionGeneration) {
        // Closed or released sockets need no fence; keep the registry bounded.
        sockets = sockets.filter { $0.value.socket?.isFinished == false }
        sockets[UUID()] = SocketEntry(generation: generation, socket: socket)
    }

    /// Synchronously fences everything sent under another generation, then
    /// wakes every request waiting for a token rotation to look again.
    func retire(keeping current: NativeSessionGeneration?) {
        for (id, entry) in requests where entry.generation != current {
            requests[id] = nil
            entry.cancel()
        }
        for (id, entry) in sockets where entry.generation != current {
            sockets[id] = nil
            entry.socket?.retire()
        }
        wakeAll()
    }

    /// Suspends until the next publication or `deadline`, whichever is first.
    func wait(until deadline: ContinuousClock.Instant) async {
        let id = UUID()
        let timer = Task { @MainActor [self] in
            try? await Task.sleep(until: deadline, clock: .continuous)
            self.wake(id)
        }
        await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                if Task.isCancelled || ContinuousClock.now >= deadline { continuation.resume() }
                else { waiters[id] = continuation }
            }
        } onCancel: {
            Task { @MainActor [self] in self.wake(id) }
        }
        timer.cancel()
    }
    private func wake(_ id: UUID) { waiters.removeValue(forKey: id)?.resume() }
    private func wakeAll() {
        let pending = waiters
        waiters.removeAll()
        for continuation in pending.values { continuation.resume() }
    }
}

extension NativeAuthorityOwner {
    /// An authenticated reader reported a change of the permitted library
    /// set. Only a report for this exact ready identity can trigger a check.
    public func recheckAccess(for identity: NativeSessionIdentity) {
        guard session.state.identity == identity, let fence = readyFence() else { return }
        driver?.send(.accessStale(epoch: fence.generation.epoch))
    }

    /// Sends one request through the verified session's route, with the
    /// session's bearer. Works the same for an HTTPS server and the direct bridge.
    ///
    /// - Every status is returned as a `NativeResponse`; only transport and
    ///   fencing failures throw (`NativeRequestError`).
    /// - An answer over the request's `maximumResponseBytes` (at most, and by
    ///   default, 32 MiB) throws `.tooLarge`. It is refused from its
    ///   `Content-Length`, or once more than that has arrived, so the rest of
    ///   it is not downloaded. It is not reachability evidence.
    /// - A 401 on the current token is reported to the shared lifecycle, which
    ///   refreshes once. Replay only if the request permits it. A second
    ///   401 is returned and reported again.
    /// - A 403 re-verifies access when `evidence` has `.accessRefusal`; no answer
    ///   reports an outage when it has `.reachability`.
    /// - Cancellation is not reachability evidence. A potentially delivered
    ///   policy change still needs a fresh verification on the same session.
    /// - If the session ends or is replaced first, it throws `.stale` and no
    ///   answer from the old session is ever returned.
    public func send(_ request: NativeRequest) async throws -> NativeResponse {
        try await send(request, retryAfterRotation: true)
    }

    /// Journaled mutations own their retry protocol. Still report a 401 to
    /// the shared lifecycle, but do not repeat a DELETE or submission inside
    /// the session transport before its journal has checked the outcome.
    func send(_ request: NativeRequest, retryAfterRotation: Bool) async throws -> NativeResponse {
        let prepared = try NativePreparedRequest(request)
        guard let fence = readyFence() else { throw NativeRequestError.notReady }
        if try NativeSessionCredential(fence.credentials.bytes).scope == .playback, !NativeViewingPolicy.permits(request) {
            return NativeResponse(status: 403)
        }
        let id = UUID()
        let work = Task { @MainActor [weak self] in
            guard let self else { throw NativeRequestError.stale }
            // The journal checkpoint or feature confirmation precedes this
            // task. A rotation or withdrawal invalidates that admission.
            if !retryAfterRotation || !prepared.replayAfterRefresh {
                guard let current = self.readyFence(), current.generation == fence.generation,
                      current.credentials == fence.credentials else { throw NativeRequestError.stale }
            }
            return try await self.deliver(prepared, generation: fence.generation, credentials: fence.credentials,
                                          retryAfterRotation: retryAfterRotation)
        }
        traffic.track(id, generation: fence.generation, cancel: { work.cancel() })
        defer { traffic.finish(id) }
        do {
            return try await withTaskCancellationHandler {
                try await work.value
            } onCancel: {
                work.cancel()
            }
        } catch {
            if sessionGeneration != fence.generation { throw NativeRequestError.stale }
            if Task.isCancelled { throw CancellationError() }
            throw error
        }
    }

    /// Send one bounded exchange on this exact login. Enrolment and TV
    /// decisions must never be automatically retried on a fresh bearer.
    func sendDeviceRequest(_ request: NativeRequest, for grant: NativeDeviceGrant,
                           authenticated: Bool = true) async throws -> NativeResponse {
        try requireDeviceGrant(grant)
        guard let fence = readyFence() else { throw NativeRequestError.notReady }
        var bounded = request
        bounded.evidence = []
        bounded.maximumResponseBytes = 65_536
        bounded.headers["User-Agent"] = NativeDeviceLogin.userAgent
        let prepared = try NativePreparedRequest(bounded)
        let id = UUID()
        let work = Task { @MainActor [weak self] in
            guard let self else { throw NativeRequestError.stale }
            try self.requireDeviceGrant(grant)
            let response = try await self.exchange(prepared, generation: fence.generation, credentials: fence.credentials,
                                                   authenticated: authenticated)
            try self.requireDeviceGrant(grant)
            return response
        }
        traffic.track(id, generation: fence.generation, cancel: { work.cancel() })
        defer { traffic.finish(id) }
        return try await withTaskCancellationHandler {
            let value = try await work.value
            try requireDeviceGrant(grant)
            return value
        } onCancel: { work.cancel() }
    }

    /// Opens a WebSocket on the verified session's route (wss for HTTPS, ws on
    /// the direct bridge's loopback), with the session's bearer on the upgrade.
    /// The socket is retired when the session ends or is replaced.
    public func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        let prepared = try NativePreparedRequest(request)
        guard let fence = readyFence() else { throw NativeRequestError.notReady }
        var headers = prepared.headers
        let login = try NativeSessionCredential(fence.credentials.bytes)
        if login.scope == .playback, !["api/v1/remote", "/api/v1/remote"].contains(request.path) {
            throw NativeRequestError.rejected(status: 403)
        }
        headers["Authorization"] = "Bearer \(login.access)"
        let task: URLSessionWebSocketTask
        do {
            task = try connection.openWebSocket(path: prepared.path, query: prepared.urlQuery, headers: headers,
                                                maximumMessageBytes: request.maximumMessageBytes)
        } catch DirectConnectionHost.Failure.invalidPath {
            throw NativeRequestError.invalidPath
        } catch {
            throw NativeRequestError.unreachable
        }
        let generation = fence.generation
        let socket = NativeWebSocket(task: task, isCurrent: { [weak self] in self?.sessionGeneration == generation })
        traffic.track(socket: socket, generation: generation)
        return socket
    }

    /// Takes one of `session.view`'s enabled recovery actions. Sign out runs
    /// `logout()`, which also revokes the session on the server.
    public func perform(_ action: ConnectionActionKind) {
        if action == .signOut {
            Task { @MainActor [weak self] in try? await self?.logout() }
            return
        }
        driver?.send(.activate(action: action))
    }

    /// Answers `NativeHostRequest.chooseServer` without a choice. A choice is
    /// answered by `connect(input:)`, which replaces the session's services.
    public func cancelServerChoice() {
        guard let op = pendingServerChoice else { return }
        pendingServerChoice = nil
        driver?.send(.effect(op: op, result: .cancelled))
    }

    /// Sends this phone's server to a TV from its scanned `ferrex://tv-setup`
    /// invite. Needs a connected route, not a signed-in session. `progress`
    /// receives `.connecting`; the first other update is returned, or nil when
    /// the TV stopped answering.
    public func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)? = nil) async throws -> TvSetupUpdate? {
        guard foreground, connection.profile != nil else { throw NativeRequestError.notReady }
        let expected = operation
        let update = try await connection.sendToTV(invite: invite, progress: { [weak self] update in
            guard self?.operation == expected else { return }
            progress?(update)
        })
        guard operation == expected else { throw NativeRequestError.stale }
        return update
    }

    /// The fence and token for a request dispatched now: only while the shared
    /// lifecycle is Ready and native permits are bound (state `.ready`, or the
    /// moment before its resume cache is reopened).
    private func readyFence() -> (generation: NativeSessionGeneration, credentials: SessionVault.Credentials)? {
        guard nativelyVerified, let generation = sessionGeneration, let candidate else { return nil }
        return (generation, candidate)
    }

    private func deliver(_ prepared: NativePreparedRequest, generation: NativeSessionGeneration,
                         credentials: SessionVault.Credentials, retryAfterRotation: Bool) async throws -> NativeResponse {
        // No access change can have gone out before dispatch.
        try Task.checkCancellation()
        // A failed transport, cancellation or oversized reply can hide a
        // committed change. Never wait for the old lease to expire or report
        // an old login's result on the new one.
        let changesAccess = prepared.evidence.contains(.accessMutation)
            && ["POST", "PUT", "PATCH", "DELETE"].contains(prepared.method)
        var verify = changesAccess
        defer {
            if verify, sessionGeneration == generation, nativelyVerified {
                driver?.send(.accessStale(epoch: generation.epoch))
            }
        }
        var sent = credentials
        var response = try await exchange(prepared, generation: generation, credentials: sent)
        if response.status == 401 {
            verify = false
            if candidate == sent {
                // Rust joins or starts the single-flight refresh; a second 401
                // on a fresh token makes it check the session instead.
                driver?.send(.unauthorized(epoch: generation.epoch))
                // The journal waits for rotation before recovering its
                // checkpoint. One-shot feature actions report the refusal now.
                guard prepared.replayAfterRefresh else { return response }
                try await awaitRotation(of: sent, generation: generation)
            }
            guard retryAfterRotation, prepared.replayAfterRefresh,
                  let rotated = candidate, rotated != sent else { return response }
            guard sessionGeneration == generation, nativelyVerified else { throw NativeRequestError.stale }
            try Task.checkCancellation()
            sent = rotated
            verify = changesAccess
            response = try await exchange(prepared, generation: generation, credentials: sent)
            if response.status == 401, candidate == sent { driver?.send(.unauthorized(epoch: generation.epoch)) }
        }
        if (400..<500).contains(response.status), response.status != 409 { verify = false }
        if response.status == 403, prepared.evidence.contains(.accessRefusal) {
            driver?.send(.accessStale(epoch: generation.epoch))
        }
        return response
    }

    private func awaitRotation(of credentials: SessionVault.Credentials, generation: NativeSessionGeneration) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while candidate == credentials, sessionGeneration == generation, ContinuousClock.now < deadline {
            await traffic.wait(until: deadline)
            try Task.checkCancellation()
        }
        guard sessionGeneration == generation else { throw NativeRequestError.stale }
    }

    private func exchange(_ prepared: NativePreparedRequest, generation: NativeSessionGeneration,
                          credentials: SessionVault.Credentials, authenticated: Bool = true) async throws -> NativeResponse {
        // Work is scheduled separately from the initial readyFence(). The
        // account or route can already have changed before the first send.
        try Task.checkCancellation()
        guard sessionGeneration == generation else { throw NativeRequestError.stale }
        var headers = prepared.headers
        if authenticated { headers["Authorization"] = "Bearer \(try NativeSessionCredential(credentials.bytes).access)" }
        let answer: NativeExchange
        do {
            answer = try await connection.exchange(path: prepared.path, query: prepared.urlQuery, method: prepared.method,
                                                   headers: headers, body: prepared.body, limit: prepared.responseLimit)
        } catch {
            try Task.checkCancellation()
            guard sessionGeneration == generation else { throw NativeRequestError.stale }
            if case DirectConnectionHost.Failure.invalidPath = error { throw NativeRequestError.invalidPath }
            if case DirectConnectionHost.Failure.stale = error { throw NativeRequestError.stale }
            if case DirectConnectionHost.Failure.tooLarge = error { throw NativeRequestError.tooLarge }
            if prepared.evidence.contains(.reachability) { driver?.send(.unreachable(epoch: generation.epoch)) }
            throw NativeRequestError.unreachable
        }
        try Task.checkCancellation()
        guard sessionGeneration == generation else { throw NativeRequestError.stale }
        if let boot = answer.headers["x-ferrex-boot"] { onServerBoot?(boot) }
        // The host refuses earlier; a port that does not is held to the same limit.
        guard answer.body.count <= prepared.responseLimit else { throw NativeRequestError.tooLarge }
        return NativeResponse(status: answer.status, headers: answer.headers, body: answer.body)
    }
}
#endif
