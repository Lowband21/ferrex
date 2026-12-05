#if os(iOS)
import AVFoundation
import Foundation
import UIKit
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// Engineering composition root. Rust owns connection authority and resume
/// policy; native generations fence only resources, async work and observations.
@MainActor
public final class NativeAuthorityOwner {
    public struct Item: Identifiable, Sendable {
        public let id: UUID
        public let title: String
    }
    public let player: AVPlayer
    public var onChange: (@MainActor () -> Void)?
    /// A local fallback registers its synchronous cancellation/surface teardown.
    public var invalidateAdditionalEngine: (@MainActor () -> Void)?
    public private(set) var items: [Item] = []
    public private(set) var status = "Choose a server"
    public private(set) var observation: NativeMediaSession.Observation?
    public private(set) var deviceID: UUID?
    public var canBrowse: Bool { lifetime?.isCurrent == true && cachePermit != nil }

    private let store: any SecretStore
    private let vault: SessionVault
    private let cache: ScopedContentCache
    private let connection: any NativeConnectionPort
    private let platformEvents: Bool
    private let transport: CookiePlaybackTransport
    private var driver: PresentationLifecycleDriver?
    private var ticket: SessionVault.Ticket?
    private var candidate: SessionVault.Credentials?
    private var selected: Selection?
    private var requestedInput: String?
    private var operation = UUID()
    private var tasks: [UUID: Task<Void, Never>] = [:]
    private var routeTask: Task<ConnectionProfile, Error>?
    private var authority: Authority?
    private var access: AccessSnapshot?
    private var verifiedDeadline: UInt64?
    private var lifetime: NativeResourceLifetime?
    private var cachePermit: ScopedContentCache.Permit?
    private var currentMedia: UUID?
    private var mediaAttempt = UUID()
    private var cacheActivation = UUID()
    private var currentTitle = ""
    private var lastCheckpointUS: UInt64 = 0
    private var checkpointTask: Task<Void, Never>?
    private var deadlineTimer: Timer?
    private var proxyTimer: Timer?
    private var proxyConfiguration: NSDictionary?
    private var foreground = false
    private var stopping = false
    private struct Selection: Codable {
        let input: String
        let server: String
        var account: String?
    }
    private struct Checkpoint: Codable {
        let positionMS: UInt64
        let durationMS: UInt64?
    }
    private lazy var boundary = NativeAuthorityBoundary(
        invalidateTransport: { [weak self] in self?.transport.invalidate() },
        clearMedia: { [weak self] in
            self?.invalidateAdditionalEngine?()
            self?.media.clearPresentation()
        },
        retireRoute: { [weak self] in self?.connection.invalidate() }
    )
    private lazy var media = NativeMediaSession(player: player,
        command: { [weak self] command in self?.command(command) },
        observation: { [weak self] value in self?.observed(value) })
    private lazy var lifecycle = ApplicationLifecycle(
        revoke: { [weak self] in self?.suspend() },
        sink: { [weak self] event in
            guard let self else { return }
            switch event {
            case .resumed:
                self.foreground = true
                self.reloadAndRecover()
            case .protectedDataAvailable:
                if UIApplication.shared.applicationState == .active {
                    self.foreground = true
                    self.reloadAndRecover()
                }
            case .backgrounded, .protectedDataUnavailable: break
            }
        })
    private lazy var network = NetworkPathObserver { [weak self] change in
        guard let self else { return }
        self.retireWork()
        switch change {
        case .changed: if self.foreground { self.recover() }
        case .localNetworkDenied: self.notify("Local Network access was denied; enable it before retrying")
        case .unavailable: self.notify("Network unavailable; playback authority revoked")
        }
    }

    public convenience init(store: any SecretStore = KeychainSecretStore(service: "app.ferrex.engineering"),
                            cacheDirectory: URL, player: AVPlayer = AVPlayer()) {
        self.init(store: store, cacheDirectory: cacheDirectory, player: player,
                  connection: DirectConnectionHost(), platformEvents: true)
    }
    init(store: any SecretStore, cacheDirectory: URL, player: AVPlayer,
         connection: any NativeConnectionPort, platformEvents: Bool) {
        self.connection = connection
        self.platformEvents = platformEvents
        self.store = store
        self.vault = SessionVault(store: store)
        self.cache = ScopedContentCache(directory: cacheDirectory)
        self.player = player
        self.transport = CookiePlaybackTransport(player: player)
        connection.beforeInvalidate = { [weak self] in self?.revoke(retireConnection: false) }
        transport.onAuthorityLoss = { [weak self] _ in self?.revoke() }
        media.beforeRevoke = { [weak self] in self?.revoke() }
    }

    private func restoreSelection() throws {
        if let bytes = try store.read("engineering-selection-v1") {
            selected = try JSONDecoder().decode(Selection?.self, from: bytes)
        } else { selected = nil }
    }
    private func reloadAndRecover() {
        do { try restoreSelection(); recover() }
        catch { revoke(); notify("Secure storage unavailable; retry after unlocking") }
    }
    public func start() throws {
        try media.start(observeSystemEvents: platformEvents)
        guard platformEvents else { try restoreSelection(); foreground = true; return }
        // Install protected-data observers before a Keychain read that can fail.
        // A locked startup must still receive the later recovery signal.
        proxyConfiguration = PlaybackCookieLease.systemProxyConfiguration()
        proxyTimer?.invalidate()
        proxyTimer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.foreground else { return }
                let configuration = PlaybackCookieLease.systemProxyConfiguration()
                let unchanged = self.proxyConfiguration?.isEqual(configuration) ?? (configuration == nil)
                if !unchanged {
                    self.proxyConfiguration = configuration
                    self.retireWork()
                    self.notify("Proxy configuration changed; reconnect to verify")
                }
            }
        }
        network.start()
        lifecycle.start()
        try restoreSelection()
    }
    public func stop() {
        guard !stopping else { return }
        stopping = true
        lifecycle.stop()
        network.stop()
        proxyTimer?.invalidate()
        proxyTimer = nil
        retireWork()
        media.stop()
        stopping = false
    }
    private func notify(_ text: String? = nil) {
        if let text { status = text }
        onChange?()
    }
    /// Every authority loss first removes permits, then cancels transports, then
    /// clears both engine surfaces, and only then may retire the secret route.
    public func revoke() { retireWork() }

    /// Withdraw native resources while Rust continues an explicitly admitted
    /// connection transition. Platform/media failures use public revoke(), which
    /// also fences all pending shared-effect completions and retires the route.
    private func revoke(retireConnection: Bool) {
        lifetime?.revoke()
        mediaAttempt = UUID()
        cacheActivation = UUID()
        lifetime = nil
        cachePermit = nil
        checkpointTask?.cancel()
        checkpointTask = nil
        authority = nil
        access = nil
        currentMedia = nil
        observation = nil
        items = []
        deadlineTimer?.invalidate()
        deadlineTimer = nil
        boundary.revoke(retireConnection: retireConnection)
        notify("Playback authority unavailable")
    }
    private func retireWork() {
        operation = UUID()
        deviceID = nil
        routeTask?.cancel()
        routeTask = nil
        for task in tasks.values { task.cancel() }
        tasks.removeAll()
        driver?.stop()
        driver = nil
        verifiedDeadline = nil
        revoke(retireConnection: true)
    }
    private func suspend() {
        foreground = false
        retireWork()
        notify("Paused — foreground verification required")
    }
    private func recover() {
        guard !stopping, foreground, let input = requestedInput ?? selected?.input else { return }
        let expected = operation
        Task { @MainActor [weak self] in
            guard let self, self.operation == expected else { return }
            do { try await self.connect(input: input) }
            catch { if !Task.isCancelled { self.notify("Connection recovery failed; retry") } }
        }
    }
    private func launch(_ work: @escaping @MainActor () async throws -> Void) {
        let id = UUID()
        let expected = operation
        tasks[id] = Task { @MainActor [weak self] in
            do {
                guard let self else { return }
                try self.require(expected)
                try await work()
            }
            catch {
                if !Task.isCancelled, self?.operation == expected {
                    self?.notify("Operation failed; retry or sign in again")
                }
            }
            self?.tasks[id] = nil
        }
    }
    private func require(_ expected: UUID) throws {
        try Task.checkCancellation()
        guard expected == operation, foreground else { throw PlaybackTransportError.staleAuthority }
    }

    /// Restores only the selected server's account candidate. Identity failures
    /// propagate without replacing a seed or silently creating another account.
    public func reconnect() async throws {
        guard let input = requestedInput ?? selected?.input else { throw PlaybackTransportError.staleAuthority }
        try await connect(input: input)
    }
    public func connect(input: String) async throws {
        guard !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw DirectConnectionHost.Failure.unavailable }
        requestedInput = input
        retireWork()
        let expected = operation
        guard foreground else { throw PlaybackTransportError.staleAuthority }
        let previous = selected
        let connection = self.connection
        let pending = Task { @MainActor in try await connection.connect(input: input) }
        routeTask = pending
        let profile = try await withTaskCancellationHandler {
            try await pending.value
        } onCancel: { pending.cancel() }
        try require(expected)
        routeTask = nil
        let identity = DeviceSigningIdentity(store: store, serverIdentity: profile.identity)
        let stableID = try await identity.deviceID()
        try require(expected)
        deviceID = stableID
        let account = previous?.server == profile.identity ? previous?.account : nil
        let selection = Selection(input: profile.savedEndpoint, server: profile.identity, account: account)
        try store.replace(JSONEncoder().encode(selection), for: "engineering-selection-v1")
        selected = selection
        candidate = nil
        ticket = nil
        if let account {
            let next = await vault.begin(.init(server: profile.identity, account: account))
            try require(expected)
            ticket = next
            candidate = try await vault.restoredCandidate(for: next)
            try require(expected)
            if let candidate { _ = try NativeSessionCredential(candidate.bytes) }
        }
        let next = PresentationLifecycleDriver(invalidateNative: { [weak self] in self?.revoke(retireConnection: false) },
                                              receive: { [weak self] step in self?.receive(step) })
        driver = next
        next.lifecycle(.resumed(sample: HostClock.sample(), sleptUS: 0))
        next.send(.start(seed: UInt64.random(in: .min ... .max), capabilities: ConnectionCapabilities(
            canQuit: false, canChangeServer: false, canResetConnection: false,
            canExportDiagnostics: false, canClearCache: false)))
    }

    public func login(username: String, password: String) async throws {
        operation = UUID()
        for task in tasks.values { task.cancel() }
        tasks.removeAll()
        revoke(retireConnection: false)
        guard let selection = selected, driver != nil else { throw PlaybackTransportError.staleAuthority }
        let expected = operation
        // End the old shared session synchronously as well as its native
        // permits. Its reverify timer must not emit old-account effects while
        // the new login is waiting on the vault or network.
        ticket = nil
        candidate = nil
        selected?.account = nil
        driver?.send(.credentialsCleared)
        try require(expected)
        try store.replace(JSONEncoder().encode(selected), for: "engineering-selection-v1")
        // A fresh login invalidates the previous vault generation before I/O.
        let pending = await vault.begin(.init(server: selection.server, account: "pending-login"))
        try require(expected)
        ticket = pending
        let bytes = try await request("api/v1/auth/login", method: "POST", headers: ["Accept": "application/x-flatbuffers"],
                                      body: ["username": username, "password": password, "device_name": "Ferrex iOS Engineering"])
        try require(expected)
        let decoded = try NativeSessionCredential(bytes)
        let next = await vault.begin(.init(server: selection.server, account: decoded.account))
        try require(expected)
        let credentials = SessionVault.Credentials(bytes: bytes)
        try await vault.publish(credentials, for: next)
        try require(expected)
        ticket = next
        candidate = credentials
        selected?.account = decoded.account
        try store.replace(JSONEncoder().encode(selected), for: "engineering-selection-v1")
        driver?.send(.signedIn(server: selection.server, account: decoded.account))
    }

    public func logout() async throws {
        let previous = ticket
        let credentials = candidate
        let logoutSelection = selected
        retireWork()
        let expected = operation
        // Durable failure stays visible; no native capability survives it.
        candidate = nil; ticket = nil
        selected?.account = nil
        var storageFailure: Error?
        do { if let previous { try await vault.revoke(previous) } }
        catch { storageFailure = error }
        try require(expected)
        do { try store.replace(JSONEncoder().encode(selected), for: "engineering-selection-v1") }
        catch { storageFailure = error }
        // A locked Keychain must not prevent revoking the captured server login.
        // Persistence failures remain visible even when remote revocation succeeds.
        // The retired route cannot be reused for a best-effort remote logout.
        // Reconnect with no content authority solely to revoke the captured login.
        if let selection = logoutSelection, let credentials {
            _ = try await connection.connect(input: selection.input)
            try require(expected)
            defer { if operation == expected { connection.invalidate() } }
            let decoded = try NativeSessionCredential(credentials.bytes)
            _ = try await request("api/v1/auth/logout", method: "POST", headers: ["Authorization": "Bearer \(decoded.access)"])
            try require(expected)
            connection.invalidate()
        }
        if let storageFailure {
            notify("Playback revoked; secure storage cleanup requires retry")
            throw storageFailure
        }
        notify("Signed out")
    }

    private func receive(_ step: ConnectionLifecycleStep) {
        // Persist the Rust lease floor before exposing a Ready view. A failed
        // write cannot be overtaken by an independently scheduled effect.
        do {
            for effect in step.effects {
                if case .persist(let slot, let bytes) = effect {
                    guard let selected else { throw PlaybackTransportError.staleAuthority }
                    try ControllerStateStore(store: store, namespace: selected.server).write(slot: slot, bytes: Data(bytes))
                }
            }
        } catch {
            retireWork()
            notify("Storage unavailable; authority remains revoked")
            return
        }
        if let view = step.view {
            switch view.state {
            case .ready(let shared, let snapshot):
                if let deadline = verifiedDeadline, foreground {
                    activate(shared, access: snapshot, deadline: deadline)
                }
            default: revoke(retireConnection: false)
            }
            notify(view.status.detail)
        }
        for effect in step.effects {
            switch effect {
            case .readStoredSession(let op):
                do {
                    if let selection = selected {
                        let state = ControllerStateStore(store: store, namespace: selection.server)
                        driver?.send(.restored(slot: connectionLifecycleSlot(), bytes: try state.read(slot: connectionLifecycleSlot())))
                    }
                    driver?.send(.effect(op: op, result: .storedSession(server: selected?.server,
                        account: candidate == nil ? nil : selected?.account)))
                } catch {
                    driver?.send(.effect(op: op, result: .failed(failure: .invalid)))
                }
            case .authorityChanged(let value):
                if value == nil { revoke(retireConnection: false) }
            case .persist, .authorityRestored, .foregrounded: break // Ready above carries the verified snapshot.
            default:
                let expected = operation
                launch { try await self.execute(effect, expected: expected) }
            }
        }
    }
    private func activate(_ shared: Authority, access snapshot: AccessSnapshot, deadline: UInt64) {
        guard let selected, shared.server == selected.server, shared.account == selected.account,
              deadline > HostClock.sample().continuousUS else { revoke(retireConnection: false); return }
        let lease: NativeResourceLifetime
        if authority == shared, let current = lifetime, current.extend(until: deadline) {
            lease = current
        } else {
            revoke(retireConnection: false)
            lease = boundary.bind(until: deadline, now: { HostClock.sample().continuousUS })
            lifetime = lease
        }
        authority = shared
        access = snapshot
        deadlineTimer?.invalidate()
        deadlineTimer = Timer.scheduledTimer(withTimeInterval: Double(deadline - min(deadline, HostClock.sample().continuousUS)) / 1_000_000,
                                             repeats: false) { [weak self, weak lease] _ in
            MainActor.assumeIsolated {
                guard let self, let lease, self.lifetime === lease, !lease.isCurrent else { return }
                self.revoke(retireConnection: false)
            }
        }
        if currentMedia != nil { media.authorize(title: currentTitle, validUntilContinuousUS: deadline) }
        let activation = UUID()
        cacheActivation = activation
        launch {
            let permit = await self.cache.activate(scope: .init(server: shared.server, account: shared.account,
                contentAccess: "\(snapshot.serverId):\(snapshot.policyRevision)"), validUntilContinuousUS: deadline, lifetime: lease)
            try lease.requireCurrent()
            guard self.lifetime === lease, self.cacheActivation == activation else { throw PlaybackTransportError.staleAuthority }
            self.cachePermit = permit
            self.notify("Verified — browse available")
        }
    }

    private func execute(_ effect: ConnectionEffect, expected: UUID) async throws {
        try require(expected)
        var op: UInt64?
        do {
            let result: ConnectionResult
            switch effect {
            case .probeServer(let id, _, _):
                op = id
                _ = try await request("api/v1/setup/status")
                result = .reachable
            case .validateSession(let id, _, _, let account):
                op = id
                let data = try await authorized("api/v1/users/me", reportFailures: false)
                let user = try object(data)["data"] as? [String: Any]
                guard user?["id"] as? String == account, let ticket, let candidate else { throw PlaybackTransportError.staleAuthority }
                // Restored candidates become durable session records only after validation.
                do { _ = try await vault.credentials(for: ticket) }
                catch SessionVault.Failure.signedOut { try await vault.publish(candidate, for: ticket) }
                result = .validated(account: account)
            case .verifyAccess(let id, _, _, let account, let nonce):
                op = id
                let started = HostClock.sample().continuousUS
                let bytes = try await authorized("api/v1/users/me/content-access", reportFailures: false, headers: [
                    "x-ferrex-content-lease": "2", "x-ferrex-verification-nonce": nonce])
                try require(expected)
                let wire = try JSONDecoder().decode(NativeAccessWire.self, from: bytes)
                guard wire.status == "success" else { throw PlaybackTransportError.staleAuthority }
                let now = HostClock.sample()
                let verdict = validateAccessVerification(snapshot: wire.data.shared, lease: wire.sharedLease,
                    receipt: RequestReceipt(nonce: nonce, startedMonoUs: started, requiresV2: true),
                    session: SessionCheck(accountId: account, current: true),
                    now: Now(monoUs: now.continuousUS, unixMs: now.unixMS))
                verifiedDeadline = nil
                if case .accepted(let grant) = verdict, case .lease(_, let deadline) = grant { verifiedDeadline = deadline }
                result = .verified(snapshot: wire.data.shared, lease: wire.sharedLease, startedMonoUs: started)
            case .refresh(let id, _, _, _):
                op = id
                // Parent rotation revokes the old media credential even though
                // Rust correctly retains the shared account epoch.
                revoke(retireConnection: false)
                guard let ticket, let rejected = candidate else { throw PlaybackTransportError.staleAuthority }
                let next = try await vault.refresh(for: ticket, rejected: rejected) { [weak self] old in
                    guard let self else { throw PlaybackTransportError.staleAuthority }
                    return try await self.rotate(old, expected: expected)
                }
                try require(expected)
                candidate = next
                result = .refreshed
            case .clearSession(let id, _, _):
                op = id
                revoke(retireConnection: false)
                let old = ticket
                ticket = nil; candidate = nil
                if let old { try await vault.revoke(old) }
                try require(expected)
                selected?.account = nil
                try store.replace(JSONEncoder().encode(selected), for: "engineering-selection-v1")
                result = .done
            case .persist(let slot, let bytes):
                guard let selection = selected else { throw PlaybackTransportError.staleAuthority }
                try ControllerStateStore(store: store, namespace: selection.server).write(slot: slot, bytes: Data(bytes))
                return
            default: return
            }
            try require(expected)
            if let op { driver?.send(.effect(op: op, result: result)) }
        } catch {
            guard expected == operation, !Task.isCancelled else { return }
            if let op {
                let failure: ConnectionFailure
                if case DirectConnectionHost.Failure.http(let status) = error { failure = .http(status: UInt16(clamping: status)) }
                else { failure = .invalid }
                driver?.send(.effect(op: op, result: .failed(failure: failure)))
            } else {
                // A failed durable controller write must not leave access visible.
                revoke(retireConnection: false)
                throw error
            }
        }
    }
    private func rotate(_ old: SessionVault.Credentials, expected: UUID) async throws -> SessionVault.Credentials {
        try require(expected)
        let decoded = try NativeSessionCredential(old.bytes)
        let bytes = try await request("api/v1/auth/refresh", method: "POST", headers: ["Accept": "application/x-flatbuffers"],
                                      body: ["refresh_token": decoded.refresh])
        try require(expected)
        guard try NativeSessionCredential(bytes).account == decoded.account else { throw PlaybackTransportError.staleAuthority }
        return .init(bytes: bytes)
    }
    private func request(_ path: String, query: [URLQueryItem] = [], method: String = "GET", headers: [String: String] = [:], body: [String: Any]? = nil) async throws -> Data {
        var headers = headers
        if headers["Accept"] == nil { headers["Accept"] = "application/json" }
        if body != nil { headers["Content-Type"] = "application/json" }
        let (bytes, code) = try await connection.request(path: path, query: query, method: method, headers: headers,
            body: try body.map { try JSONSerialization.data(withJSONObject: $0) })
        guard (200..<300).contains(code) else { throw DirectConnectionHost.Failure.http(code) }
        guard bytes.count <= 32 * 1024 * 1024 else { throw PlaybackTransportError.staleAuthority }
        return bytes
    }
    private func authorized(_ path: String, query: [URLQueryItem] = [], reportFailures: Bool = true, method: String = "GET", headers: [String: String] = [:], body: [String: Any]? = nil) async throws -> Data {
        guard let candidate else { throw PlaybackTransportError.staleAuthority }
        let credential = try NativeSessionCredential(candidate.bytes)
        var headers = headers
        headers["Authorization"] = "Bearer \(credential.access)"
        let expected = operation
        let shared = authority
        do {
            let bytes = try await request(path, query: query, method: method, headers: headers, body: body)
            try require(expected)
            guard self.candidate == candidate else { throw PlaybackTransportError.staleAuthority }
            return bytes
        } catch {
            if reportFailures, expected == operation, self.candidate == candidate, let shared {
                revoke(retireConnection: false)
                if case DirectConnectionHost.Failure.http(let code) = error {
                    if code == 401 { driver?.send(.unauthorized(epoch: shared.epoch)) }
                    else if code == 403 { driver?.send(.accessStale(epoch: shared.epoch)) }
                    else { driver?.send(.unreachable(epoch: shared.epoch)) }
                } else { driver?.send(.unreachable(epoch: shared.epoch)) }
            }
            throw error
        }
    }
    private func object(_ bytes: Data) throws -> [String: Any] {
        guard let value = try JSONSerialization.jsonObject(with: bytes) as? [String: Any] else { throw PlaybackTransportError.invalidTicket }
        return value
    }

    /// Bounded movie browse for the engineering flow, using authenticated shared
    /// API identities and reference hydration. Full parity navigation is deferred.
    public func browse() async throws {
        guard let lifetime, let access else { throw PlaybackTransportError.staleAuthority }
        try lifetime.requireCurrent()
        let bytes = try await authorized("api/v1/media/query", method: "POST", body: [
            "filters": ["media_type": "movie", "genres": [], "library_ids": access.permittedLibraryIds],
            "sort": ["primary": "title", "order": "ascending"], "pagination": ["offset": 0, "limit": 20]])
        try lifetime.requireCurrent()
        guard let rows = try object(bytes)["data"] as? [[String: Any]] else { throw PlaybackTransportError.invalidTicket }
        let ids = rows.compactMap { $0["id"] as? [String: String] }
        if ids.isEmpty { items = []; notify("No available movies"); return }
        let requestID = UUID().uuidString.lowercased()
        let requested = Set(ids.compactMap { $0["Movie"] })
        let hydrated = try await authorized("api/v1/media/references:resolve", method: "POST", body: [
            "schema_version": 1, "request_id": requestID, "media_ids": ids,
            "expected": ["account_id": access.accountId, "server_id": access.serverId,
                         "policy_revision": access.policyRevision, "corpus_revision": access.corpusRevision]])
        try lifetime.requireCurrent()
        guard let envelope = try object(hydrated)["data"] as? [String: Any],
              envelope["schema_version"] as? Int == 1, envelope["request_id"] as? String == requestID,
              let scope = envelope["authority"] as? [String: Any],
              scope["account_id"] as? String == access.accountId, scope["server_id"] as? String == access.serverId,
              scope["policy_revision"] as? Int64 == access.policyRevision,
              scope["corpus_revision"] as? Int64 == access.corpusRevision,
              let entries = envelope["items"] as? [[String: Any]], entries.count == ids.count else {
            revoke(retireConnection: false)
            throw PlaybackTransportError.staleAuthority
        }
        items = entries.compactMap { row in
            guard let identity = row["media_id"] as? [String: String], let movieID = identity["Movie"], requested.contains(movieID),
                  let library = row["library_id"] as? String, access.permittedLibraryIds.contains(library),
                  let reference = row["reference"] as? [String: Any], let movie = reference["Movie"] as? [String: Any],
                  movie["id"] as? String == movieID, movie["library_id"] as? String == library,
                  let title = movie["title"] as? String, let file = movie["file"] as? [String: Any],
                  let id = file["id"] as? String, let uuid = UUID(uuidString: id) else { return nil }
            return Item(id: uuid, title: title)
        }
        notify("Choose a movie")
    }

    public func play(_ item: Item, resume: Bool = true) async throws {
        guard let lease = lifetime, let permit = cachePermit, let deadline = verifiedDeadline,
              items.contains(where: { $0.id == item.id }) else { throw PlaybackTransportError.staleAuthority }
        try lease.requireCurrent()
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() {
            revoke()
            throw PlaybackTransportError.proxyIsolationUnavailable
        }
        let attempt = UUID()
        mediaAttempt = attempt
        transport.invalidate()
        invalidateAdditionalEngine?()
        media.clearPresentation()
        currentMedia = nil
        observation = nil
        await checkpointTask?.value
        try lease.requireCurrent()
        guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        let endpoint = try connection.mediaEndpoint(mediaID: item.id, lifetime: lease)
        var fact: ProgressFact = .absent
        if let bytes = try await cache.read(item.id.uuidString, permit: permit) {
            let saved = try JSONDecoder().decode(Checkpoint.self, from: bytes)
            fact = .recorded(row: ProgressRow(positionMs: saved.positionMS, durationMs: saved.durationMS,
                                               completed: false, pendingMutation: false))
        }
        try lease.requireCurrent()
        guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        let position = startPositionMs(start: resume ? .saved : .fromBeginning, fact: fact, policy: serverResumePolicy()) ?? 0
        try await transport.replace(endpoint: endpoint) { [weak self] in
            guard let self else { throw PlaybackTransportError.staleAuthority }
            try lease.requireCurrent()
            let bytes = try await self.authorized("api/v1/stream/\(item.id.uuidString.lowercased())/ticket", query: [URLQueryItem(name: "transport", value: "cookie_v1")])
            try lease.requireCurrent()
            guard let object = try self.object(bytes)["data"] else { throw PlaybackTransportError.invalidTicket }
            return try JSONDecoder().decode(PlaybackCookieTicket.self, from: JSONSerialization.data(withJSONObject: object))
        }
        try lease.requireCurrent()
        guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
        if position > 0 {
            let sought = await player.seek(to: CMTime(seconds: Double(position) / 1000, preferredTimescale: 1000), toleranceBefore: .zero, toleranceAfter: .zero)
            try lease.requireCurrent()
            guard mediaAttempt == attempt else { throw PlaybackTransportError.staleAuthority }
            guard sought else { throw PlaybackTransportError.renewalFailed }
        }
        currentMedia = item.id
        currentTitle = item.title
        media.authorize(title: item.title, validUntilContinuousUS: deadline)
        player.play()
    }
    public func pause() { command(.pause) }
    public func resume() { command(.play) }
    public func seek(seconds: Double) { command(.seek(seconds: seconds)) }
    private func command(_ command: NativeMediaSession.Command) {
        guard lifetime?.isCurrent == true, currentMedia != nil else { revoke(retireConnection: false); return }
        if connection.profile?.direct == true, !PlaybackCookieLease.systemProxyIsDisabled() { revoke(); return }
        switch command {
        case .play: player.play()
        case .pause: player.pause(); checkpoint()
        case .seek(let seconds):
            guard seconds.isFinite, seconds >= 0 else { return }
            player.seek(to: CMTime(seconds: seconds, preferredTimescale: 1000))
        }
    }
    private func observed(_ value: NativeMediaSession.Observation) {
        guard lifetime?.isCurrent == true, currentMedia != nil else { return }
        observation = value
        onChange?()
        if value.observedAtContinuousUS >= lastCheckpointUS + 5_000_000 { checkpoint() }
    }
    private func checkpoint() {
        guard let lease = lifetime, lease.isCurrent, let permit = cachePermit, let media = currentMedia,
              !transport.replacingItem else { return }
        let position = player.currentTime().seconds
        let duration = player.currentItem?.duration.seconds ?? .nan
        guard position.isFinite, position >= 0, position < Double(UInt64.max / 1000) else { return }
        let durationMS = duration.isFinite && duration > 0 && duration < Double(UInt64.max / 1000) ? UInt64(duration * 1000) : nil
        let saved = Checkpoint(positionMS: UInt64(position * 1000), durationMS: durationMS)
        lastCheckpointUS = HostClock.sample().continuousUS
        checkpointTask = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                try Task.checkCancellation()
                try lease.requireCurrent()
                try await self.cache.write(JSONEncoder().encode(saved), name: media.uuidString, permit: permit)
            } catch {
                if lease.isCurrent, !Task.isCancelled { self.notify("Could not save playback position") }
            }
        }
    }
}
#endif
