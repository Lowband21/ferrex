import Foundation
import FerrexConnectFfi
import FerrexFoundation

/// A new context for each visit or action. A write never implicitly
/// refreshes, retries or changes which login it uses.
@MainActor
struct AccountContext {
    let data: LiveClientData
    let session: FeatureSession
    let client: AccountClientHandle

    init(features: LiveFeatureData) throws {
        guard let session = features.session else { throw NativeRequestError.notReady }
        let data = try features.current(session)
        guard let identity = data.verifiedIdentity, try features.verified(identity) == session else {
            throw NativeRequestError.stale
        }
        self.session = session
        self.data = data
        self.client = try AccountClientHandle(grant: session.grant,
                                              deviceSession: identity.deviceSessionID.uuidString.lowercased(),
                                              full: session.fullAccess)
    }

    /// Authorization failures on management routes are not evidence that
    /// already verified content access has been withdrawn.
    func read<T: Sendable>(_ request: FeatureRequest,
                            _ decode: @escaping @Sendable (AccountClientHandle, ClientCoreAnswer) throws -> T) async throws -> T {
        try await data.feature(request, in: session, content: false) { [client] answer in
            try decode(client, answer)
        }
    }

    /// A transport failure or a malformed success does not establish the
    /// outcome of a write. Reconcile with reads, never replay a password.
    /// A refusal does: nothing changed, and the server says why.
    func change<T: Sendable>(_ request: FeatureRequest, refreshAccess: Bool = false,
                              _ decode: @escaping @Sendable (AccountClientHandle, ClientCoreAnswer) throws -> T) async throws -> T {
        try data.requireCurrent(session)
        do {
            return try await data.feature(request, in: session, content: false, refreshAccess: refreshAccess) { [client] a in
                do { return try decode(client, a) }
                catch let error as ResponseError where error.isRefusal {
                    throw AccountPageError.refused(ServerRefusal.sentence(a.body))
                }
            }
        } catch {
            guard data.featureSession == session else { throw NativeRequestError.stale }
            guard case AccountPageError.refused = error else { throw AccountPageError.uncertain }
            throw error
        }
    }

    func profile() async throws -> ProfileInfo {
        try await read(client.profile()) { client, a in
            try client.decodeProfile(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func rights() async throws -> AccountRights {
        try await read(client.permissions()) { client, a in
            try client.decodePermissions(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func deviceRows() async throws -> [DeviceRecord] {
        let trusted = try await read(client.trusted()) { client, a in
            try client.decodeTrusted(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        return try await read(client.devices()) { client, a in
            try client.decodeDevices(trusted: trusted, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }

    func changeDevice(_ id: String, action: DeviceAction, name: String? = nil) async throws {
        guard let row = try await deviceRows().first(where: { $0.id == id }),
              action == .rename || action == .remove || !row.revoked,
              action != .forgetTrust || row.remembered else { throw AccountPageError.refused() }
        let request = try client.changeDevice(action: action, target: id, name: name)
        let allocatedName = try await change(request) { client, a in
            try client.changedDevice(action: action, target: id, name: name,
                                     status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        // The page already asks this device to sign in again on self-removal.
        if row.current, action != .rename { return }
        guard let refreshed = try? await deviceRows() else { throw AccountPageError.uncertain }
        let actual = refreshed.first { $0.id == id }
        switch action {
        case .rename:
            guard let allocatedName, let actual, actual.name == allocatedName,
                  actual.revoked == row.revoked else { throw AccountPageError.uncertain }
        case .revoke:
            guard actual?.revoked != false else { throw AccountPageError.uncertain }
        case .forgetTrust:
            guard actual?.remembered != true else { throw AccountPageError.uncertain }
        case .remove:
            guard actual == nil else { throw AccountPageError.uncertain }
        }
    }

    func sessions() async throws -> [SignInRecord] {
        try await read(client.signIns()) { client, a in
            try client.decodeSignIns(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
    }
}

extension LiveFeatureData: AccountServiceSource, AccountProfileSource, AccountDevicesSource, AccountSignInsSource {
    func overview() async throws -> AccountOverview {
        let context = try AccountContext(features: self)
        let profile: ProfileInfo
        let rights: AccountRights
        do {
            profile = try await context.profile()
            rights = try await context.rights()
        } catch ResponseError.Unauthorized {
            throw AccountServiceError.denied
        } catch ResponseError.Forbidden {
            throw AccountServiceError.denied
        }
        try context.data.requireCurrent(context.session)
        return AccountOverview(username: profile.username, displayName: profile.displayName,
                               permissions: AccountPermissions(rights))
    }

    func subtitleMode() async throws -> AccountSubtitleMode? {
        let context = try AccountContext(features: self)
        do {
            return try await context.read(context.client.preferences()) { client, a in
                try client.decodeSubtitles(expected: nil, status: a.status, retryAfter: a.retryAfter, body: a.body)?.mode
            }
        } catch ResponseError.NotFound {
            return nil
        }
    }

    func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode? {
        let context = try AccountContext(features: self)
        let expected: SubtitlePreference = switch mode {
        case .auto: .auto
        case .on: .on
        case .off: .off
        }
        return try await context.change(context.client.setSubtitles(mode: expected)) { client, a in
            try client.decodeSubtitles(expected: expected, status: a.status, retryAfter: a.retryAfter, body: a.body)?.mode
        }
    }

    func profile() async throws -> AccountProfile {
        let profile = try await AccountContext(features: self).profile()
        return AccountProfile(username: profile.username, displayName: profile.displayName)
    }

    func save(displayName: String, password: AccountPasswordChange?) async throws -> AccountProfileSaveResult {
        let context = try AccountContext(features: self)
        let request = try context.client.editProfile(displayName: displayName, current: password?.current, new: password?.new)
        let updated = try await context.change(request) { client, a in
            try client.editedProfile(displayName: displayName, status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        if password != nil { return .passwordChanged }
        guard let readBack = try? await context.profile(), readBack == updated else { throw AccountPageError.uncertain }
        return .saved(AccountProfile(username: readBack.username, displayName: readBack.displayName))
    }

    func devices() async throws -> [AccountDevice] {
        try await AccountContext(features: self).deviceRows().map { row in
            AccountDevice(id: row.id, name: row.name, platform: row.platform, revoked: row.revoked,
                          pinConfigured: row.pinConfigured, lastActivity: Date(accountMilliseconds: row.activityMs),
                          lastSeen: Date(accountMilliseconds: row.seenMs), remembered: row.remembered)
        }
    }

    func rename(device id: String, to name: String) async throws {
        try await AccountContext(features: self).changeDevice(id, action: .rename, name: name)
    }

    func removeAccess(device id: String) async throws {
        try await AccountContext(features: self).changeDevice(id, action: .revoke)
    }

    func removeDevice(device id: String) async throws {
        try await AccountContext(features: self).changeDevice(id, action: .remove)
    }

    func forgetTrust(device id: String) async throws {
        try await AccountContext(features: self).changeDevice(id, action: .forgetTrust)
    }

    func signIns() async throws -> [AccountSignIn] {
        try await AccountContext(features: self).sessions().map { row in
            AccountSignIn(id: row.id, deviceName: row.deviceName, lastActive: Date(accountMilliseconds: row.activeMs),
                          ipAddress: row.ipAddress)
        }
    }

    func signOut(signIn id: String) async throws {
        let context = try AccountContext(features: self)
        guard try await context.sessions().contains(where: { $0.id == id }) else { throw AccountPageError.refused() }
        try await context.change(context.client.endSignIn(session: id)) { client, a in
            try client.endedSignIn(status: a.status, retryAfter: a.retryAfter, body: a.body)
        }
        guard let sessions = try? await context.sessions(), !sessions.contains(where: { $0.id == id }) else {
            throw AccountPageError.uncertain
        }
    }
}

extension AccountPermissions {
    init(_ rights: AccountRights) { self.init(roles: Set(rights.roles), granted: Set(rights.granted)) }
}

private extension ResponseError {
    /// The server has decided, so nothing changed.
    var isRefusal: Bool {
        switch self {
        case .Unauthorized, .Forbidden, .Conflict, .NotFound, .Rejected, .Preparing: true
        default: false
        }
    }
}

private extension Date {
    init(accountMilliseconds value: Int64) { self.init(timeIntervalSince1970: Double(value) / 1000) }
}

private extension SubtitlePreference {
    var mode: AccountSubtitleMode {
        switch self {
        case .auto: .auto
        case .on: .on
        case .off: .off
        }
    }
}
