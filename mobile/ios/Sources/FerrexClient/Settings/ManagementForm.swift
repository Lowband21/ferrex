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
/// forces a refresh before a second submission. Credentials are never part of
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
    private(set) var rights: AccountRights?
    private(set) var user: ManagedUser?
    private(set) var access: UserAccess?
    private(set) var library: ManagedLibrary?
    private(set) var policy: LibraryAccess?
    private(set) var originalRules: SecurityRules?
    private(set) var roles: [ManagedRole] = []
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

    init(source: LiveFeatureData, session: FeatureSession, target: ManagementTarget) {
        self.source = source
        self.session = session
        self.target = target
    }

    func allows(_ right: String) -> Bool { rights?.granted.contains(right) == true }
    var isSelf: Bool { user?.id == session.scope.grant.accountID }

    func load() async {
        guard !busy, !finished, !ready, source.session == session else { return }
        busy = true
        defer { busy = false }
        message = nil
        do {
            let context = try await AdministrationContext(features: source, expected: session)
            rights = context.api.rights()
            switch target {
            case .user(let key):
                if let key {
                    guard let person = try await context.users().first(where: { $0.id == key }) else {
                        throw FeatureRequestError.Stale
                    }
                    user = person
                    username = person.username
                    details = UserDraft(displayName: person.displayName, email: person.email, avatarUrl: person.avatarUrl,
                                         active: person.active)
                    if allows("users:manage_roles") {
                        roles = try await context.roles()
                        let assigned = try await context.permissions(of: key)
                        guard Set(assigned.roles).isSubset(of: roles.map(\.id)) else { throw FeatureRequestError.Stale }
                        access = assigned
                        selectedRoles = Set(assigned.roles)
                        permissions = try await context.catalog()
                    }
                    if rights?.administrator == true {
                        signIns = try await context.sessions(of: key)
                        if allows("libraries:read") {
                            let policy = try await context.policy(of: key)
                            choices = try await context.libraries()
                            guard Set(policy.libraries).isSubset(of: choices.map(\.id)) else { throw FeatureRequestError.Stale }
                            self.policy = policy
                            allLibraries = policy.all
                            selectedLibraries = Set(policy.libraries)
                        }
                    }
                } else {
                    guard allows("users:create"), allows("users:read") else { throw AccountServiceError.denied }
                    if allows("users:manage_roles") { roles = try await context.roles() }
                }
            case .personalLibrary:
                // The verified directory supplies this row's ownership and
                // capabilities. It has no movie/series settings to decode.
                guard allows("libraries:read") else { throw AccountServiceError.denied }
            case .library(let key):
                if let key {
                    guard let row = try await context.libraries().first(where: { $0.id == key }) else {
                        throw FeatureRequestError.Stale
                    }
                    library = row
                    configuration = LibraryDraft(row.settings)
                } else if !allows("libraries:create") || !allows("libraries:read") {
                    throw AccountServiceError.denied
                }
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
            if message == nil { message = "Change confirmed." }
            finished = true
        } catch FeatureRequestError.Invalid {
            message = "Check the fields and try again."
        } catch AccountPageError.uncertain {
            finished = true
            message = "The result couldn’t be confirmed. Refresh before making another change."
        } catch {
            finished = true
            message = "The request was refused or the settings changed. Close and refresh."
        }
    }
}
