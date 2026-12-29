import Foundation
import FerrexConnectFfi

/// Host-only credential transaction boundary. These tickets are NOT shared
/// Authority/OpId: the presentation controller still owns content authority.
public actor SessionVault {
    public struct Scope: Codable, Hashable, Sendable {
        public let server: String
        public let account: String
        public init(server: String, account: String) {
            self.server = server
            self.account = account
        }
    }
    public struct Ticket: Equatable, Sendable {
        fileprivate let id: UUID
        public let scope: Scope
    }
    /// Wire decoding belongs to the shared/native API adapter. Store its complete
    /// token bundle as one opaque value, never independently write refresh/access.
    public struct Credentials: Codable, Equatable, Sendable {
        public let bytes: Data
        public init(bytes: Data) { self.bytes = bytes }
    }
    public struct PendingOperation: Codable, Equatable, Sendable {
        public let id: UUID
        public let payload: Data
        public init(id: UUID, payload: Data) { self.id = id; self.payload = payload }
    }
    public enum Failure: Error { case stale, signedOut, corrupt, tooLarge }
    private struct Record: Codable {
        let version: Int
        let scope: Scope
        var credentials: Credentials?
        var pending: [PendingOperation]
        // Independent of the account, login, signing key and device. Older
        // records acquire a random marker name on their next publication.
        var removalID: UUID?
        var downloads: SavedLogin?
    }
    /// The key lives in the same device-only Keychain item as the login.
    /// Revocation clears it atomically even when no playback UI is mounted.
    public struct SavedLogin: Codable, Sendable, CustomStringConvertible {
        let scope: Scope
        let generation: UUID
        let installation: UUID
        public let server: String
        fileprivate let secret: Data
        public var description: String { "SavedLogin(redacted)" }
        public var id: UUID { installation }
        public var account: String { scope.account }

        public func open(root: String, quota: UInt64) throws -> CatalogStorageHandle {
            try CatalogStorageHandle(root: root, secret: secret, installation: installation.uuidString.lowercased(),
                                     server: server, account: account, quota: quota)
        }
    }

    func savedLogin(scope: Scope, createFor server: String? = nil,
                    generation: UUID? = nil) throws -> SavedLogin? {
        guard var saved = try load(scope), let credentials = saved.credentials,
              let login = try? NativeSessionCredential(credentials.bytes),
              login.scope == .full, login.account == scope.account,
              generation == nil || login.loginGeneration == generation else { return nil }
        if let old = saved.downloads {
            guard old.scope == scope, old.generation == login.loginGeneration, old.secret.count == 32,
                  server == nil || old.server == server else { throw Failure.stale }
            return old
        }
        guard let server, UUID(uuidString: server) != nil, generation == login.loginGeneration,
              record?.credentials == credentials, ticket?.scope == scope else { return nil }
        let value = SavedLogin(scope: scope, generation: login.loginGeneration, installation: UUID(),
                               server: server, secret: catalogDownloadSecret())
        saved.downloads = value
        try persist(saved)
        record = saved
        return value
    }

    private struct Refresh {
        let id: UUID
        let task: Task<Credentials, Error>
    }
    private let store: any SecretStore
    private var ticket: Ticket?
    private var record: Record?
    private var refresh: Refresh?
    private let removalDirectory: URL?
    private var restoredRemovalID: UUID?
    private struct Removal { let id: UUID? }
    private var unfinishedRevocations: [Scope: Removal] = [:]

    public init(store: any SecretStore) {
        self.store = store
        removalDirectory = nil
    }

    init(store: any SecretStore, removalDirectory: URL?) {
        self.store = store
        self.removalDirectory = removalDirectory
    }

    private func key(_ scope: Scope) throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        // Keychain account names are opaque strings, not filesystem paths.
        // Encoding the canonical public scope is collision-free and portable.
        return "session-v1-" + (try encoder.encode(scope)).base64EncodedString()
    }
    private func persist(_ value: Record) throws {
        let bytes = try JSONEncoder().encode(value)
        guard bytes.count <= 256 * 1_024 else { throw Failure.tooLarge }
        try store.replace(bytes, for: key(value.scope))
    }
    private func require(_ supplied: Ticket) throws {
        guard ticket == supplied else { throw Failure.stale }
    }

    /// Call synchronously with the host's authority/bridge invalidation when
    /// starting login or switching server/account. Cancels stale refresh work.
    public func begin(_ scope: Scope) -> Ticket {
        refresh?.task.cancel()
        refresh = nil
        record = nil
        restoredRemovalID = nil
        let next = Ticket(id: UUID(), scope: scope)
        ticket = next
        return next
    }

    /// A restored credential is only a candidate for server validation. Neither
    /// this method nor process startup publishes it as an authenticated session.
    public func restoredCandidate(for supplied: Ticket) throws -> Credentials? {
        try require(supplied)
        let saved = try load(supplied.scope)
        restoredRemovalID = saved?.removalID
        return saved?.credentials
    }

    private func load(_ scope: Scope) throws -> Record? {
        try finishRevocation(of: scope)
        guard let bytes = try store.read(key(scope)) else { return nil }
        guard bytes.count <= 256 * 1_024 else { throw Failure.corrupt }
        let saved: Record
        do { saved = try JSONDecoder().decode(Record.self, from: bytes) }
        catch { throw Failure.corrupt }
        guard saved.version == 1, saved.scope == scope else { throw Failure.corrupt }
        if let id = saved.removalID, try markedForRemoval(id) {
            unfinishedRevocations[scope] = Removal(id: id)
            try finishRevocation(of: scope)
            return nil
        }
        return saved
    }

    /// Complete login/validated restoration only after the durable write. The
    /// supplied ticket prevents an old callback publishing into a newer login.
    public func publish(_ credentials: Credentials, for supplied: Ticket) throws {
        try require(supplied)
        guard record == nil, refresh == nil else { throw Failure.stale }
        let old = try load(supplied.scope)
        let generation = (try? NativeSessionCredential(credentials.bytes))?.loginGeneration
        let next = Record(version: 1, scope: supplied.scope, credentials: credentials,
                          pending: old?.pending ?? [], removalID: removalDirectory == nil ? nil : UUID(),
                          downloads: old?.downloads.flatMap { $0.generation == generation ? $0 : nil })
        try persist(next)
        record = next
    }

    public func credentials(for supplied: Ticket) throws -> Credentials {
        try require(supplied)
        guard let credentials = record?.credentials else { throw Failure.signedOut }
        return credentials
    }

    /// All concurrent 401s for one login await one rotation. A refresh closure
    /// must classify revocation and report it to the shared connection rules;
    /// transient failures must not be silently turned into a new identity/login.
    public func refresh(for supplied: Ticket, rejected: Credentials,
                        using operation: @escaping @Sendable (Credentials) async throws -> Credentials) async throws -> Credentials {
        try require(supplied)
        let current: Credentials
        if let published = record?.credentials {
            // A late 401 joins an already committed rotation. Only a published
            // credential may be returned without another server validation.
            if rejected != published { return published }
            current = published
        } else {
            // An expired restored access token may still have a valid refresh
            // credential. Keep it unpublished until server rotation succeeds.
            guard let restored = try restoredCandidate(for: supplied), restored == rejected else { throw Failure.signedOut }
            current = restored
        }
        if let refresh {
            let result = try await refresh.task.value
            try require(supplied)
            return result
        }
        let id = UUID()
        let task = Task<Credentials, Error> {
            do {
                let next = try await operation(current)
                try Task.checkCancellation()
                return try self.finishRefresh(next, previous: current, ticket: supplied, id: id)
            } catch {
                self.failRefresh(id: id)
                throw error
            }
        }
        refresh = Refresh(id: id, task: task)
        let result = try await task.value
        try require(supplied)
        return result
    }

    private func finishRefresh(_ next: Credentials, previous: Credentials, ticket supplied: Ticket, id: UUID) throws -> Credentials {
        try require(supplied)
        guard refresh?.id == id else { throw Failure.stale }
        var value: Record
        if let published = record {
            value = published
        } else {
            guard let restored = try load(supplied.scope) else { throw Failure.signedOut }
            value = restored
        }
        guard value.credentials == previous else { throw Failure.stale }
        value.credentials = next
        if removalDirectory != nil, value.removalID == nil { value.removalID = UUID() }
        // A failed persistence leaves the old complete bundle in memory; never
        // expose half a rotation or claim it survived process termination.
        try persist(value)
        record = value
        refresh = nil
        return next
    }
    private func failRefresh(id: UUID) {
        if refresh?.id == id { refresh = nil }
    }

    /// Revokes in-memory credentials before attempting storage. Failures are
    /// surfaced: the host must keep authority revoked and present recovery.
    /// Relaunch always validates a stored candidate; storage is never a lease.
    public func revoke(_ supplied: Ticket) throws {
        try require(supplied)
        refresh?.task.cancel()
        refresh = nil
        unfinishedRevocations[supplied.scope] = Removal(id: record?.removalID ?? restoredRemovalID)
        record = nil
        restoredRemovalID = nil
        ticket = nil
        try finishRevocation(of: supplied.scope)
    }

    private func finishRevocation(of scope: Scope) throws {
        guard let removal = unfinishedRevocations[scope] else { return }
        do {
            try persist(Record(version: 1, scope: scope, credentials: nil, pending: []))
        } catch {
            // Keep the in-memory block even if both local stores fail. The
            // original Keychain error must remain visible to the caller.
            if let id = removal.id { try? markForRemoval(id) }
            throw error
        }
        unfinishedRevocations[scope] = nil
        if let id = removal.id, let removalDirectory {
            let file = removalDirectory.appendingPathComponent(id.uuidString)
            if (try? file.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true {
                try? FileManager.default.removeItem(at: file)
            }
        }
    }

    /// A failed Keychain write can outlive this process. An empty, protected
    /// file can only suppress restoration of the exact record that named it.
    /// No account or server information goes into the name or file.
    private func markForRemoval(_ id: UUID) throws {
        guard var directory = removalDirectory else { return }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let file = directory.appendingPathComponent(id.uuidString)
        #if os(iOS)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
        try Data().write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        #else
        try Data().write(to: file, options: .atomic)
        #endif
    }

    private func markedForRemoval(_ id: UUID) throws -> Bool {
        guard let removalDirectory else { return false }
        do {
            _ = try FileManager.default.attributesOfItem(atPath: removalDirectory.appendingPathComponent(id.uuidString).path)
            return true
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
            return false
        } catch {
            throw Failure.corrupt
        }
    }

    public func enqueue(_ operation: PendingOperation, for supplied: Ticket) throws {
        try require(supplied)
        guard var next = record, next.credentials != nil else { throw Failure.signedOut }
        if next.pending.contains(where: { $0.id == operation.id }) { return }
        next.pending.append(operation)
        try persist(next)
        record = next
    }
    /// Replay only after the shared controller re-verifies content access;
    /// operations keep their IDs for server-side idempotency across relaunch.
    public func pending(for supplied: Ticket) throws -> [PendingOperation] {
        try require(supplied)
        guard let record else { throw Failure.signedOut }
        return record.pending
    }
    public func acknowledge(_ id: UUID, for supplied: Ticket) throws {
        try require(supplied)
        guard var next = record else { throw Failure.signedOut }
        next.pending.removeAll { $0.id == id }
        try persist(next)
        record = next
    }
}
