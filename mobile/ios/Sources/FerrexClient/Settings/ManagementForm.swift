import Foundation
import Observation
import FerrexConnectFfi

enum ManagementTarget: Hashable, Identifiable {
    case user(String?)
    case library(String?)
    case personalLibrary(String)
    case security
    var id: Self { self }
}

enum ManagementAction: Identifiable {
    case control(ScanRun, ScanControl)
    case saveUser
    case saveRoles
    case permission(String, Bool)
    case end(SignInRecord)
    case savePolicy
    case removeUser
    case saveLibrary
    case removeLibrary
    case saveSecurity

    var id: String { title }
    var title: String {
        switch self {
        case .control(_, let action):
            switch action {
            case .pause: "Pause scan"
            case .resume: "Resume scan"
            case .cancel: "Cancel scan"
            }
        case .saveUser: "Save account"
        case .saveRoles: "Replace assigned roles"
        case .permission(_, let grant): grant ? "Grant permission" : "Deny permission"
        case .end: "End sign-in"
        case .savePolicy: "Change library access"
        case .removeUser: "Delete account"
        case .saveLibrary: "Save library"
        case .removeLibrary: "Delete library"
        case .saveSecurity: "Replace security settings"
        }
    }
    var destructive: Bool {
        switch self {
        case .end, .removeUser, .removeLibrary, .control(_, .cancel): true
        default: false
        }
    }
}

/// An editor lives for one explicit action. A terminal or ambiguous result
/// forces a refresh before a second submission. A refusal changed nothing, so
/// it leaves the form open with what was written. Credentials are never part of
/// the view's navigation state or an error message.
@Observable @MainActor
final class ManagementForm: Identifiable {
    let source: LiveFeatureData
    let session: FeatureSession
    let target: ManagementTarget
    private(set) var busy = false
    private(set) var ready = false
    private(set) var finished = false
    private(set) var message: String?
    private(set) var confirmed = false
    private(set) var rights: AccountRights?
    private(set) var user: ManagedUser?
    private(set) var access: UserAccess?
    private(set) var library: ManagedLibrary?
    private(set) var policy: LibraryAccess?
    /// This login does not see every library that the account can use.
    private(set) var hidesLibraries = false
    private(set) var originalRules: SecurityRules?
    private(set) var roles: [ManagedRole] = []
    /// The roles that this login may give to the account or take from it.
    private(set) var turnable: Set<String> = []
    private(set) var permissions: [PermissionInfo] = []
    private(set) var choices: [ManagedLibrary] = []
    private(set) var signIns: [SignInRecord] = []
    private(set) var scans: [ScanRun]?
    private(set) var scanMessage: String?
    var username = ""
    var details = UserDraft(displayName: "", email: nil, avatarUrl: nil, active: true)
    var selectedRoles: Set<String> = []
    var selectedLibraries: Set<String> = []
    var allLibraries = false
    var rules: SecurityDraft?
    var configuration = LibraryDraft()
    /// Only administrators touch an administrator.
    private var touches = false

    init(source: LiveFeatureData, session: FeatureSession, target: ManagementTarget) {
        self.source = source
        self.session = session
        self.target = target
    }

    private var operatorRights: AccountPermissions { rights.map { AccountPermissions($0) } ?? AccountPermissions() }
    var isAdministrator: Bool { operatorRights.isAdministrator }
    func allows(_ right: String) -> Bool { operatorRights.allows(right) }
    var isSelf: Bool { user?.id == session.scope.grant.accountID }

    /// The name, the contact fields and whether the account can sign in.
    var edits: Bool { user == nil ? allows("users:create") : touches && allows("users:update") }
    /// The roles and the libraries.
    var decides: Bool { touches && allows("users:manage_roles") }
    /// Single permissions. Administrators have them all, and nobody takes one from themselves.
    var overrides: Bool { decides && !isSelf && access?.administrator == false }
    var setsPassword: Bool { user == nil ? edits : isAdministrator && !isSelf }
    var endsSignIns: Bool { isSelf || touches && allows("users:update") }
    /// An administrator has to lose that role first, whoever wants to delete the account.
    var deletes: Bool { allows("users:delete") && !isSelf && access?.administrator == false }

    /// Why nothing here can be changed, for somebody who may only look.
    var readOnly: String? {
        let locked = switch target {
        case .user: !edits && !decides
        case .library(let key): key != nil && !allows("libraries:update")
        case .personalLibrary: false
        case .security: !allows("server:update_settings")
        }
        guard ready, locked else { return nil }
        return access?.administrator == true
            ? "Only an administrator can change an administrator." : "You can see this, but not change it."
    }

    func load() async {
        guard !busy, !finished, !ready, source.session == session else { return }
        busy = true
        defer { busy = false }
        message = nil
        do {
            let context = try await AdministrationContext(features: source, expected: session)
            rights = context.api.rights()
            switch target {
            case .user(let key?):
                try await loadUser(key, from: context)
            case .user(nil):
                guard allows("users:create"), allows("users:read") else { throw AccountServiceError.denied }
                if allows("users:manage_roles") { try await loadRoles(from: context) }
            case .personalLibrary:
                // The verified directory supplies this row's ownership and
                // capabilities. It has no movie/series settings to decode.
                guard operatorRights.allowsAny(AccountPermissions.libraries) else { throw AccountServiceError.denied }
            case .library(let key?):
                guard let row = try await context.libraries().first(where: { $0.id == key }) else {
                    throw FeatureRequestError.Stale
                }
                library = row
                configuration = LibraryDraft(row.settings)
            case .library(nil):
                guard allows("libraries:create") else { throw AccountServiceError.denied }
            case .security:
                let current = try await context.security()
                originalRules = current
                rules = SecurityDraft(current)
            }
            try await context.recheck()
            ready = true
        } catch {
            finished = true
            message = "These settings are unavailable. Close and refresh before continuing."
        }
    }

    private func loadUser(_ key: String, from context: AdministrationContext) async throws {
        guard let person = try await context.users().first(where: { $0.id == key }) else { throw FeatureRequestError.Stale }
        let assigned = try await context.permissions(of: key)
        user = person
        username = person.username
        details = UserDraft(displayName: person.displayName, email: person.email, avatarUrl: person.avatarUrl,
                            active: person.active)
        access = assigned
        selectedRoles = Set(assigned.roles)
        touches = context.api.mayTouch(target: assigned)
        if allows("users:manage_roles") {
            try await loadRoles(from: context)
            guard selectedRoles.isSubset(of: roles.map(\.id)) else { throw FeatureRequestError.Stale }
            if !assigned.administrator { permissions = try await context.catalog() }
        }
        // An older server shows these two only to administrators.
        do { signIns = try await context.sessions(of: key) } catch ResponseError.Forbidden {}
        do {
            let current = try await context.policy(of: key)
            choices = try await context.libraries()
            guard Set(current.libraries).isSubset(of: choices.map(\.id)) else { throw FeatureRequestError.Stale }
            policy = current
            allLibraries = current.all
            selectedLibraries = Set(current.libraries)
        } catch ResponseError.Forbidden {
            hidesLibraries = true
        }
    }

    private func loadRoles(from context: AdministrationContext) async throws {
        roles = try await context.roles()
        turnable = Set(roles.filter { context.api.mayTurn(role: $0, target: access) }.map(\.id))
    }

    func checkScans() async {
        guard let library, source.session == session, ready, !finished, !busy, allows("libraries:scan") else { return }
        busy = true
        scans = nil
        scanMessage = nil
        defer { busy = false }
        do {
            let context = try await AdministrationContext(features: source, expected: session)
            scans = try await context.activeRuns(library: library.id)
        } catch {
            scanMessage = "The server couldn’t confirm active scans for this library."
        }
    }

    func perform(_ action: ManagementAction, password: String = "") async {
        guard source.session == session, ready, !finished, !busy else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            let context = try await AdministrationContext(features: source, expected: session)
            guard context.api.rights() == rights else { throw AccountServiceError.denied }
            switch (action, target) {
            case (.control(let run, let control), .library(.some)):
                guard run.library == library?.id, scans?.contains(run) == true else { throw FeatureRequestError.Stale }
                let result = try await context.control(run, action: control)
                message = "Scan request accepted. Current status is \(result.phase.label.lowercased())."
            case (.saveUser, .user(nil)):
                _ = try await context.create(username: username, fields: details.fields, password: password,
                                             roles: selectedRoles.sorted())
            case (.saveUser, .user(.some)):
                guard let user else { throw FeatureRequestError.Stale }
                try await context.update(user, fields: details.fields, password: password.isEmpty ? nil : password)
            case (.saveRoles, .user(.some)):
                guard let access else { throw FeatureRequestError.Stale }
                try await context.assign(access, roles: selectedRoles.sorted())
            case (.permission(let name, let grant), .user(.some)):
                guard let access else { throw FeatureRequestError.Stale }
                try await context.setPermission(access, permission: name, granted: grant, reason: nil)
            case (.end(let item), .user(.some)):
                guard let user, signIns.contains(item) else { throw FeatureRequestError.Stale }
                try await context.endSession(item, of: user.id)
            case (.savePolicy, .user(.some)):
                guard let policy else { throw FeatureRequestError.Stale }
                try await context.changePolicy(policy, all: allLibraries, libraries: allLibraries ? [] : selectedLibraries.sorted())
            case (.removeUser, .user(.some)):
                guard let user else { throw FeatureRequestError.Stale }
                try await context.remove(user)
            case (.saveLibrary, .library):
                let verified = try await context.saveLibrary(original: library, settings: configuration.settings)
                if !verified { message = "Library created. It will appear when your access refreshes." }
            case (.removeLibrary, .library(.some)):
                guard let library else { throw FeatureRequestError.Stale }
                try await context.removeLibrary(library)
            case (.saveSecurity, .security):
                guard let rules, let originalRules else { throw FeatureRequestError.Stale }
                try await context.saveSecurity(originalRules, desired: rules.rules)
            default: throw FeatureRequestError.Invalid
            }
            confirmed = true
            if message == nil { message = "Change confirmed." }
            finished = true
        } catch FeatureRequestError.Invalid {
            message = "Check the fields and try again."
        } catch AccountPageError.refused(let words) {
            message = words ?? "The server refused this change."
        } catch AccountPageError.uncertain {
            finished = true
            message = "The result couldn’t be confirmed. Refresh before making another change."
        } catch {
            finished = true
            message = "The request was refused or the settings changed. Close and refresh."
        }
    }
}
