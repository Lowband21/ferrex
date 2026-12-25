import Foundation
import FerrexConnectFfi
import FerrexFoundation

/// A visit captures the same verified login as the underlying transport.
/// A new page or action starts by reading the operator's effective rights.
@MainActor
struct AdministrationContext {
    let account: AccountContext
    let api: AdministrationHandle

    init(features: LiveFeatureData, expected: FeatureSession? = nil) async throws {
        let account = try AccountContext(features: features)
        guard account.session.fullAccess, expected == nil || expected == account.session else {
            throw NativeRequestError.stale
        }
        self.account = account
        self.api = try await Self.permissions(account)
    }

    private static func permissions(_ account: AccountContext) async throws -> AdministrationHandle {
        try await account.read(account.client.permissions()) { client, a in
            try client.administration(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    /// A potentially slow form read may span a permission change. Check
    /// again before sending any command or publishing privileged details.
    func recheck() async throws {
        let latest = try await Self.permissions(account)
        guard latest.rights() == api.rights() else { throw AccountServiceError.denied }
        try account.data.requireCurrent(account.session)
    }

    func read<T: Sendable>(_ request: FeatureRequest,
                           _ decode: @escaping @Sendable (AdministrationHandle, ClientCoreAnswer) throws -> T) async throws -> T {
        try await account.read(request) { [api] _, answer in try decode(api, answer) }
    }

    func users() async throws -> [ManagedUser] {
        let directory = try api.users()
        var users: [ManagedUser] = []
        while true {
            let page = try await account.read(directory.request()) { _, a in
                try directory.accept(status: a.status, retryAfter: a.retryAfter, body: a.body)
            }
            users.append(contentsOf: page.users)
            if page.complete { return users }
        }
    }

    func roles() async throws -> [ManagedRole] {
        try await read(api.roles()) { api, a in
            try api.decodeRoles(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func libraries() async throws -> [ManagedLibrary] {
        try await read(api.libraries()) { api, a in
            try api.decodeLibraries(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func catalog() async throws -> [PermissionInfo] {
        try await read(api.catalog()) { api, a in
            try api.decodeCatalog(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func permissions(of user: String) async throws -> UserAccess {
        try await read(api.access(user: user)) { api, a in
            try api.decodeAccess(user: user, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func policy(of user: String) async throws -> LibraryAccess {
        try await read(api.policy(user: user)) { api, a in
            try api.decodePolicy(user: user, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func sessions(of user: String) async throws -> [SignInRecord] {
        try await read(api.signIns(user: user)) { api, a in
            try api.decodeSignIns(user: user, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func security(expected: SecurityRules? = nil) async throws -> SecurityRules {
        try await read(api.security()) { api, a in
            try api.decodeSecurity(expected: expected, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    private func submit(_ action: OperatorActionHandle, refreshAccess: Bool = false) async throws -> String {
        try await recheck()
        return try await account.change(action.request(), refreshAccess: refreshAccess) { _, answer in
            try action.acknowledge(status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    private func requireUnchanged(_ user: ManagedUser) async throws {
        guard try await users().first(where: { $0.id == user.id }) == user else { throw FeatureRequestError.Stale }
    }

    /// The server has no idempotency key for creation. Look for an existing
    /// username on every attempt, including after an uncertain prior reply.
    func create(username: String, fields: UserFields, password: String, roles ids: [String] = []) async throws -> String {
        let key = username.trimmingCharacters(in: .whitespacesAndNewlines)
        guard try await !users().contains(where: { $0.username.caseInsensitiveCompare(key) == .orderedSame }) else {
            throw AccountPageError.refused("There is already an account with this name.")
        }
        if !ids.isEmpty {
            let available = try await roles()
            guard Set(ids).isSubset(of: available.map(\.id)) else { throw FeatureRequestError.Stale }
        }
        let created = try await submit(api.createUser(username: key, fields: fields, roles: ids, password: password))
        // The creation receipt carries role names. Verify explicit assignments
        // by ID before telling the operator that all changes were accepted.
        if !ids.isEmpty {
            guard let actual = try? await permissions(of: created), actual.roles == ids.sorted() else {
                throw AccountPageError.uncertain
            }
        }
        return created
    }

    func update(_ user: ManagedUser, fields: UserFields, password: String? = nil) async throws {
        try await requireUnchanged(user)
        _ = try await submit(api.editUser(user: user.id, fields: fields, newPassword: password))
    }

    func remove(_ user: ManagedUser) async throws {
        try await requireUnchanged(user)
        _ = try await submit(api.deleteUser(user: user.id))
        guard let fresh = try? await users(), !fresh.contains(where: { $0.id == user.id }) else {
            throw AccountPageError.uncertain
        }
    }

    func assign(_ original: UserAccess, roles selected: [String]) async throws {
        let choices = try await roles()
        guard Set(selected + original.roles).isSubset(of: choices.map(\.id)),
              try await permissions(of: original.user) == original else { throw FeatureRequestError.Stale }
        _ = try await submit(api.assign(user: original.user, roles: selected))
        guard let actual = try? await permissions(of: original.user), actual.roles == selected.sorted() else {
            throw AccountPageError.uncertain
        }
    }

    func setPermission(_ original: UserAccess, permission: String, granted: Bool, reason: String?) async throws {
        guard try await catalog().contains(where: { $0.name == permission }),
              try await permissions(of: original.user) == original else { throw FeatureRequestError.Stale }
        let action = try api.setPermission(user: original.user, permission: permission, granted: granted, reason: reason)
        _ = try await submit(action)
        guard let actual = try? await permissions(of: original.user),
              (granted ? actual.granted : actual.denied).contains(permission) else { throw AccountPageError.uncertain }
    }

    func changePolicy(_ original: LibraryAccess, all: Bool, libraries selected: [String]) async throws {
        let available = try await libraries().map(\.id)
        guard Set(selected + original.libraries).isSubset(of: available),
              try await policy(of: original.user) == original else { throw FeatureRequestError.Stale }
        let access = LibraryAccess(user: original.user, revision: original.revision, all: all, libraries: selected)
        _ = try await submit(api.setPolicy(access: access), refreshAccess: original.user == account.session.scope.grant.accountID)
    }

    func endSession(_ session: SignInRecord, of user: String) async throws {
        guard try await sessions(of: user).contains(where: { $0.id == session.id }) else { throw FeatureRequestError.Stale }
        _ = try await submit(api.endSignIn(user: user, session: session.id))
        guard let current = try? await sessions(of: user), !current.contains(where: { $0.id == session.id }) else {
            throw AccountPageError.uncertain
        }
    }

    func saveSecurity(_ original: SecurityRules, desired: SecurityRules) async throws {
        let current = try await security()
        let request = try api.setSecurity(original: original, current: current, desired: desired)
        try await recheck()
        _ = try await account.change(request) { [api] _, answer in
            try api.decodeSecurity(expected: desired, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
        guard (try? await security(expected: desired)) != nil else { throw AccountPageError.uncertain }
    }

    /// False means the server returned a creation receipt but the grant
    /// must be renewed before the new library can be read back.
    func saveLibrary(original: ManagedLibrary?, settings: LibrarySettings) async throws -> Bool {
        let prior = try await libraries()
        let request: FeatureRequest
        let operation: LibraryOperation
        if let original {
            guard prior.contains(original) else { throw FeatureRequestError.Stale }
            request = try api.editLibrary(original: original, settings: settings)
            operation = .update
        } else {
            guard !prior.contains(where: {
                $0.settings.name == settings.name && $0.settings.kind == settings.kind && $0.settings.paths == settings.paths
            }) else { throw AccountPageError.refused("There is already a library with this name and these folders.") }
            request = try api.createLibrary(settings: settings)
            operation = .create
        }
        let id = try await sendLibrary(request, operation, library: original?.id)
        if operation == .create, !account.session.scope.permits(id) { return false }
        guard let rows = try? await libraries(), rows.first(where: { $0.id == id })?.settings == settings else {
            throw AccountPageError.uncertain
        }
        return true
    }

    func removeLibrary(_ library: ManagedLibrary) async throws {
        guard try await libraries().contains(library) else { throw FeatureRequestError.Stale }
        _ = try await sendLibrary(api.deleteLibrary(library: library.id), .delete, library: library.id)
        guard let fresh = try? await libraries(), !fresh.contains(where: { $0.id == library.id }) else {
            throw AccountPageError.uncertain
        }
    }

    private func sendLibrary(_ request: FeatureRequest, _ operation: LibraryOperation, library: String?) async throws -> String {
        try await recheck()
        return try await account.change(request, refreshAccess: true) { [api] _, a in
            try api.changedLibrary(operation: operation, library: library, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }
}

extension LiveFeatureData: AdministrationSource {
    func users() async throws -> [AdministrationUser] {
        let context = try await AdministrationContext(features: self)
        let rows = try await context.users()
        try await context.recheck()
        return rows.map {
            AdministrationUser(id: $0.id, username: $0.username, displayName: $0.displayName,
                               roles: $0.roles, isActive: $0.active)
        }
    }

    func roles() async throws -> [AdministrationRole] {
        let context = try await AdministrationContext(features: self)
        let rows = try await context.roles()
        try await context.recheck()
        return rows.map { AdministrationRole(id: $0.id, name: $0.name, summary: $0.summary, permissions: $0.permissions) }
    }

    func libraries() async throws -> [AdministrationLibrary] {
        let context = try await AdministrationContext(features: self)
        let rows = try await context.libraries()
        try await context.recheck()
        return rows.map {
            AdministrationLibrary(id: $0.id, name: $0.settings.name, kind: $0.settings.kind == .movie ? "movies" : "series",
                                  enabled: $0.settings.enabled)
        }
    }
}
