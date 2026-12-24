import Foundation
@testable import FerrexClient

@MainActor
final class SettingsFakeProfileSource: AccountProfileSource {
    var current = AccountProfile(username: "alice", displayName: "Alice")
    var saveAnswer: Result<AccountProfileSaveResult, AccountPageError> =
        .success(.saved(AccountProfile(username: "alice", displayName: "Alice")))
    private(set) var saves: [(name: String, password: AccountPasswordChange?)] = []

    func profile() async throws -> AccountProfile { current }

    func save(displayName: String, password: AccountPasswordChange?) async throws -> AccountProfileSaveResult {
        saves.append((name: displayName, password: password))
        return try saveAnswer.get()
    }
}

@MainActor
final class SettingsFakeDevicesSource: AccountDevicesSource {
    var list: [AccountDevice] = []
    var allocatedName: String?
    private(set) var changes: [String] = []

    func devices() async throws -> [AccountDevice] { list }

    func rename(device id: String, to name: String) async throws {
        changes.append("rename:\(id):\(name)")
        if let index = list.firstIndex(where: { $0.id == id }) { list[index].name = allocatedName ?? name }
    }

    func removeAccess(device id: String) async throws { changes.append("revoke:\(id)") }
    func forgetTrust(device id: String) async throws { changes.append("trust:\(id)") }
    func removeDevice(device id: String) async throws {
        changes.append("remove:\(id)")
        list.removeAll { $0.id == id }
    }
}

@MainActor
final class SettingsFakeSignInsSource: AccountSignInsSource {
    var list = [
        AccountSignIn(id: "s1", deviceName: "iPhone", lastActive: Date(timeIntervalSince1970: 1_790_000_000),
                      ipAddress: "192.0.2.1"),
        AccountSignIn(id: "s2", lastActive: Date(timeIntervalSince1970: 1_780_000_000)),
    ]
    private(set) var signedOut: [String] = []

    func signIns() async throws -> [AccountSignIn] { list }

    func signOut(signIn id: String) async throws {
        signedOut.append(id)
        list.removeAll { $0.id == id }
    }
}

@MainActor
final class SettingsFakeAdministrationSource: AdministrationSource {
    var fails = false
    let userList = [
        AdministrationUser(id: "u1", username: "alice", displayName: "Alice Liddell", roles: ["admin", "viewer"]),
        AdministrationUser(id: "u2", username: "bob", isActive: false),
    ]

    func users() async throws -> [AdministrationUser] {
        if fails { throw AccountPageError.failed }
        return userList
    }

    func roles() async throws -> [AdministrationRole] {
        [AdministrationRole(id: "r1", name: "admin", summary: "Everything", permissions: ["users:manage_roles"])]
    }

    func libraries() async throws -> [AdministrationLibrary] {
        [AdministrationLibrary(id: "l1", name: "Movies", kind: "movies"),
         AdministrationLibrary(id: "l2", name: "Shows", kind: "series", enabled: false)]
    }
}
