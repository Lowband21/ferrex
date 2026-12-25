import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

final class LiveAdministrationTests: XCTestCase {
    private let permissions = "api/v1/users/me/permissions"
    private let users = "api/v1/users"

    private func answer(_ data: Data, _ edit: (inout [String: Any]) -> Void) throws -> NativeResponse {
        var value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var body = try XCTUnwrap(value["data"] as? [String: Any])
        edit(&body)
        value["data"] = body
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: value))
    }

    private func operatorRights(_ grants: [String] = []) throws -> NativeResponse {
        try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["permissions"] = Dictionary(uniqueKeysWithValues: grants.map { ($0, true) })
        }
    }

    @MainActor
    func testDirectoryAndRolesRequireFreshGrantsAndClearOldRowsOnDenial() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, corpus: ClientCoreCorpus.accountPermissions)
        fixture.json.answer(users, corpus: ClientCoreCorpus.adminUsers)
        fixture.json.answer("api/v1/roles", corpus: ClientCoreCorpus.adminRoles)
        let source = fixture.data.features
        let page = AdministrationListPage(page: .users, source: source)
        await page.reload()
        XCTAssertEqual(page.users.map(\.isActive), [true, false])
        let roles = try await source.roles()
        XCTAssertEqual(roles.first?.permissions, ["media:stream"])
        fixture.json.answer(permissions, try operatorRights(["users:manage_roles"]))
        await page.reload()
        XCTAssertTrue(page.users.isEmpty)
        XCTAssertEqual(fixture.json.count(users), 1)
        XCTAssertTrue(fixture.json.requests.allSatisfy { !$0.evidence.contains(.accessRefusal) })
    }

    @MainActor
    func testAnIncompleteSecondPageAndAChangedActorCannotPublishPrivateRows() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, corpus: ClientCoreCorpus.accountPermissions)
        let first = try answer(ClientCoreCorpus.adminUsers.body) { $0["total"] = 3 }
        let last = try answer(ClientCoreCorpus.adminUsers.body) { body in
            body["users"] = []
            body["total"] = 3
            body["offset"] = 2
        }
        fixture.json.answer(users, first, last)
        let page = AdministrationListPage(page: .users, source: fixture.data.features)
        await page.reload()
        XCTAssertTrue(page.users.isEmpty)
        XCTAssertEqual(fixture.json.requests.last?.query.last, NativeRequest.QueryItem("offset", "2"))
        fixture.json.answer(users, corpus: ClientCoreCorpus.adminUsers)
        fixture.json.answer(permissions, NativeResponse(status: 200, body: ClientCoreCorpus.accountPermissions.body),
                            try operatorRights())
        await page.reload()
        XCTAssertTrue(page.users.isEmpty)
    }

    @MainActor
    func testARevokedGrantBetweenConfirmationAndDispatchStopsDeletion() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let granted = try operatorRights(["users:read", "users:delete"])
        fixture.json.answer(permissions, granted, try operatorRights(["users:read"]))
        fixture.json.answer(users, corpus: ClientCoreCorpus.adminUsers)
        let admin = try await AdministrationContext(features: fixture.data.features)
        let rows = try await admin.users()
        do {
            try await admin.remove(try XCTUnwrap(rows.first))
            XCTFail("A role was withdrawn")
        } catch AccountServiceError.denied {}
        XCTAssertFalse(fixture.json.requests.contains(where: { $0.method == .delete }))
    }

    @MainActor
    func testPermissionChangesAreVerifiedAgainstTheTargetWithoutUsingItsRights() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, corpus: ClientCoreCorpus.accountPermissions)
        fixture.json.answer("api/v1/roles", corpus: ClientCoreCorpus.adminRoles)
        let target = LibraryFixtures.id(1)
        let path = users + "/" + target
        let start = try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["user_id"] = target
            body["roles"] = []
        }
        let after = try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["user_id"] = target
            body["roles"] = [["id": LibraryFixtures.id(0xe2), "name": "user"]]
        }
        fixture.json.answer(path + "/permissions", start, start, after)
        fixture.json.answer(path + "/roles", NativeResponse(status: 200, body: Data(#"{"status":"success","data":null}"#.utf8)))
        let context = try await AdministrationContext(features: fixture.data.features)
        let base = try await context.permissions(of: target)
        try await context.assign(base, roles: [LibraryFixtures.id(0xe2)])
        XCTAssertEqual(fixture.json.count(path + "/roles"), 1)
        XCTAssertEqual(fixture.json.count(path + "/permissions"), 3)
        XCTAssertFalse(context.api.rights().administrator)
    }

    @MainActor
    func testAServerSwitchInvalidatesTheOriginalLibraryEditorBeforeSaving() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, try operatorRights(["libraries:read", "libraries:update"]))
        fixture.json.answer("api/v1/libraries", corpus: ClientCoreCorpus.adminLibraries)
        let source = fixture.data.features
        let form = ManagementForm(source: source, session: try XCTUnwrap(source.session), target: .library(CorpusSession.movies))
        await form.load()
        XCTAssertTrue(form.ready)
        XCTAssertEqual(form.configuration.name, "Cinema")
        let sent = fixture.json.paths()
        fixture.data.follow(.ready(CorpusSession.identity(serverID: LibraryFixtures.id(0x77))))
        form.configuration.name = "Renamed"
        await form.perform(.saveLibrary)
        XCTAssertEqual(fixture.json.paths(), sent)
    }

    @MainActor
    func testAnAmbiguousUserCreateIsNotReplayedAndADuplicateNameIsRefused() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, try operatorRights(["users:read", "users:create"]))
        let read = NativeResponse(status: 200, body: ClientCoreCorpus.adminUsers.body)
        fixture.json.answer(users, read, NativeResponse(status: 503), read)
        let source = fixture.data.features
        let form = ManagementForm(source: source, session: try XCTUnwrap(source.session), target: .user(nil))
        await form.load()
        XCTAssertTrue(form.ready)
        form.username = "visitor"
        form.details.displayName = "Visitor"
        await form.perform(.saveUser, password: "fixture only")
        await form.perform(.saveUser, password: "fixture only")
        XCTAssertTrue(form.finished)
        let again = try await AdministrationContext(features: source)
        do {
            _ = try await again.create(username: "SAMPLE-1", fields: form.details.fields, password: "fixture only")
            XCTFail("The login name was already present")
        } catch AccountPageError.refused {}
        XCTAssertEqual(fixture.json.requests.filter { $0.method == .post }.count, 1)
    }

    @MainActor
    func testEditorCannotInheritRowsFromAnEarlierVisitOrEnterADifferentPage() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        fixture.json.answer(permissions, corpus: ClientCoreCorpus.accountPermissions)
        fixture.json.answer(users, corpus: ClientCoreCorpus.adminUsers)
        let page = AdministrationListPage(page: .users, source: fixture.data.features)
        await page.reload()
        let id = try XCTUnwrap(page.users.first?.id)
        XCTAssertNil(page.editor(.library(id)))
        XCTAssertNil(page.editor(.user(LibraryFixtures.id(0xf00))))
        let early = try XCTUnwrap(page.editor(.user(id)))
        fixture.data.follow(.authenticating(server: LibraryFixtures.server))
        fixture.data.follow(.ready(CorpusSession.identity()))
        let count = fixture.json.requests.count
        XCTAssertNil(page.editor(.user(id)))
        await early.load()
        XCTAssertFalse(early.ready)
        XCTAssertEqual(fixture.json.requests.count, count)
        await page.reload()
        XCTAssertNotNil(page.editor(.user(id)))
    }

    @MainActor
    func testOnlyEditingMyOwnLibraryPolicyRequestsNewAccessForThisDevice() async throws {
        for user in [CorpusSession.account, LibraryFixtures.id(1)] {
            let fixture = CorpusDataFixture()
            await fixture.ready()
            let rights = String(decoding: ClientCoreCorpus.accountPermissions.body, as: UTF8.self)
                .replacingOccurrences(of: "operator", with: "admin")
            fixture.json.answer(permissions, NativeResponse(status: 200, body: Data(rights.utf8)))
            fixture.json.answer("api/v1/libraries", corpus: ClientCoreCorpus.adminLibraries)
            let path = "api/v1/admin/users/\(user)/content-access"
            let original = try answer(ClientCoreCorpus.adminPolicy.body) { body in
                body["account_id"] = user
                body["revision"] = 7
            }
            let changed = try answer(ClientCoreCorpus.adminPolicy.body) { body in
                body["account_id"] = user
                body["revision"] = 8
                body["library_ids"] = [String]()
            }
            fixture.json.answer(path, original, original, changed)
            let context = try await AdministrationContext(features: fixture.data.features)
            let policy = try await context.policy(of: user)
            try await context.changePolicy(policy, all: false, libraries: [])
            let final = try XCTUnwrap(fixture.json.requests.last)
            XCTAssertEqual(final.method, .put)
            XCTAssertFalse(final.replayAfterRefresh)
            XCTAssertEqual(final.path, path)
            XCTAssertEqual(final.evidence.contains(.accessMutation), user == CorpusSession.account)
            XCTAssertTrue(fixture.json.requests.dropLast().allSatisfy { !$0.evidence.contains(.accessMutation) })
        }
    }

    @MainActor
    func testSecurityDraftPreservesAllGroupsAndLeavesReviewIntact() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let rights = String(decoding: ClientCoreCorpus.accountPermissions.body, as: UTF8.self)
            .replacingOccurrences(of: "operator", with: "admin")
        fixture.json.answer(permissions, NativeResponse(status: 200, body: Data(rights.utf8)))
        let source = fixture.data.features
        let context = try await AdministrationContext(features: source)
        let original = try context.api.decodeSecurity(expected: nil, status: 200, retryAfter: nil,
                                                      body: ClientCoreCorpus.adminSecurity.body)
        var draft = SecurityDraft(original)
        XCTAssertEqual(draft.rules, original)
        draft.adminPasswordPolicy.minLength = 18
        draft.deviceTrustPolicy.pinMaxAttempts = 3
        XCTAssertEqual(original.adminPasswordPolicy.minLength, 12)
        XCTAssertEqual(original.deviceTrustPolicy.pinMaxAttempts, 5)
        XCTAssertEqual(draft.rules.adminPasswordPolicy.minLength, 18)
        XCTAssertEqual(draft.rules.deviceTrustPolicy.pinMaxAttempts, 3)
        XCTAssertEqual(draft.rules.userPasswordPolicy, original.userPasswordPolicy)
        XCTAssertEqual(draft.rules.pinPolicy, original.pinPolicy)
    }

    private let subject = LibraryFixtures.id(1)
    private var signIns: String { "api/v1/admin/users/\(subject)/sessions" }
    private var content: String { "api/v1/admin/users/\(subject)/content-access" }

    /// The server's answers for the page of `subject`, who has the role `target`, to somebody with these rights.
    @MainActor
    private func prepare(_ fixture: CorpusDataFixture, rights: [String], role: String = "operator",
                         target: String = "user") async throws {
        await fixture.ready()
        let roles: [(name: String, id: String, permissions: [String])] = [
            ("user", LibraryFixtures.id(0xe2), ["media:stream"]), ("admin", LibraryFixtures.id(0xe3), ["users:manage_roles"]),
            ("scanner", LibraryFixtures.id(0xe4), ["libraries:scan"]),
        ]
        func list(_ rows: [[String: Any]]) throws -> NativeResponse {
            NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": rows] as [String: Any]))
        }
        fixture.json.answer(permissions, try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["permissions"] = Dictionary(uniqueKeysWithValues: rights.map { ($0, true) })
            body["roles"] = [["id": LibraryFixtures.id(0xe1), "name": role]]
        })
        fixture.json.answer(users, corpus: ClientCoreCorpus.adminUsers)
        fixture.json.answer("\(users)/\(subject)/permissions", try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["user_id"] = subject
            body["permissions"] = ["media:stream": true]
            body["roles"] = roles.filter { $0.name == target }.map { ["id": $0.id, "name": $0.name] }
        })
        fixture.json.answer("api/v1/roles", try answer(ClientCoreCorpus.adminRoles.body) { body in
            body["roles"] = roles.map { ["id": $0.id, "name": $0.name, "permissions": $0.permissions] as [String: Any] }
        })
        fixture.json.answer("api/v1/permissions", try list([["name": "media:stream", "category": "media"],
                                                            ["name": "libraries:scan", "category": "libraries"]]))
        fixture.json.answer(signIns, try list([["id": LibraryFixtures.id(0xafe), "user_id": subject, "device_name": "Tablet",
                                                "last_active": 1_700_000_000]]))
        fixture.json.answer(content, corpus: ClientCoreCorpus.adminPolicy)
        fixture.json.answer("api/v1/libraries", corpus: ClientCoreCorpus.adminLibraries)
    }

    /// The page of `subject` as they open it.
    @MainActor
    private func opened(_ fixture: CorpusDataFixture) async throws -> ManagementForm {
        let source = fixture.data.features
        let form = ManagementForm(source: source, session: try XCTUnwrap(source.session), target: .user(subject))
        await form.load()
        XCTAssertTrue(form.ready)
        return form
    }

    @MainActor
    private func offers(_ form: ManagementForm) -> [String] {
        let all = [("edit", form.edits), ("password", form.setsPassword), ("roles and libraries", form.decides),
                   ("permissions", form.overrides), ("end sign-ins", form.endsSignIns), ("delete", form.deletes)]
        return all.filter { $0.1 }.map { $0.0 }
    }

    @MainActor
    func testWhoeverMayOnlyLookReadsAnAccountAndIsOfferedNothing() async throws {
        let fixture = CorpusDataFixture()
        try await prepare(fixture, rights: ["users:read"])
        let form = try await opened(fixture)
        XCTAssertEqual(form.readOnly, "You can see this, but not change it.")
        XCTAssertEqual(offers(form), [])
        XCTAssertEqual(form.policy?.libraries, [CorpusSession.movies])
        XCTAssertEqual(form.signIns.map(\.deviceName), ["Tablet"])
        XCTAssertEqual(fixture.json.count("api/v1/roles") + fixture.json.count("api/v1/permissions"), 0, "The server refuses these")
    }

    @MainActor
    func testOnlyAnAdministratorIsOfferedToChangeOne() async throws {
        let accounts = ["users:read", "users:create", "users:update", "users:delete", "users:manage_roles"]
        let (manages, touches, administers) = (CorpusDataFixture(), CorpusDataFixture(), CorpusDataFixture())
        try await prepare(manages, rights: accounts)
        let ordinary = try await opened(manages)
        XCTAssertNil(ordinary.readOnly)
        XCTAssertEqual(offers(ordinary), ["edit", "roles and libraries", "permissions", "end sign-ins", "delete"])
        XCTAssertEqual(ordinary.turnable, [LibraryFixtures.id(0xe2)], "Nobody gives a right that they do not have")
        XCTAssertFalse(ordinary.allows("libraries:scan"))

        try await prepare(touches, rights: accounts, target: "admin")
        let refused = try await opened(touches)
        XCTAssertEqual(refused.readOnly, "Only an administrator can change an administrator.")
        XCTAssertEqual(offers(refused), [])
        XCTAssertEqual(refused.turnable, [])

        try await prepare(administers, rights: [], role: "admin", target: "admin")
        let administrator = try await opened(administers)
        XCTAssertNil(administrator.readOnly)
        XCTAssertEqual(offers(administrator), ["edit", "password", "roles and libraries", "end sign-ins"],
                       "An administrator has every right, and loses the role before the account")
        XCTAssertEqual(administrator.turnable.count, 3)
        XCTAssertEqual(administers.json.count("api/v1/permissions"), 0)
    }

    /// The account of somebody who sees more than the operator does, and one on a server that shows
    /// sign-ins and libraries only to administrators.
    @MainActor
    func testAnAccountOpensWithoutThePartsThatTheOperatorDoesNotSee() async throws {
        let (hidden, older) = (CorpusDataFixture(), CorpusDataFixture())
        try await prepare(hidden, rights: ["users:read", "users:update"])
        hidden.json.answer(content, try answer(ClientCoreCorpus.adminPolicy.body) { $0["library_ids"] = [LibraryFixtures.id(0xa9)] })
        let partly = try await opened(hidden)
        XCTAssertTrue(partly.hidesLibraries)
        XCTAssertNil(partly.policy)
        XCTAssertEqual(offers(partly), ["edit", "end sign-ins"])

        try await prepare(older, rights: ["users:read", "users:update"])
        older.json.answer(signIns, NativeResponse(status: 403))
        older.json.answer(content, NativeResponse(status: 403))
        let without = try await opened(older)
        XCTAssertTrue(without.signIns.isEmpty)
        XCTAssertNil(without.policy)
        XCTAssertTrue(without.edits)
    }

    @MainActor
    func testARefusedChangeSaysWhyAndKeepsWhatWasWritten() async throws {
        let fixture = CorpusDataFixture()
        try await prepare(fixture, rights: ["users:read", "users:update"])
        let form = try await opened(fixture)
        let saved = try answer(ClientCoreCorpus.adminUsers.body) { body in
            guard var person = (body["users"] as? [[String: Any]])?.first else { return XCTFail("Missing user fixture") }
            person["display_name"] = "Anna"
            body = person
        }
        fixture.json.answer("\(users)/\(subject)", ServerSample.refusal(409, "Email already exists"), saved)
        form.details.displayName = "Anna"
        await form.perform(.saveUser)
        XCTAssertEqual(form.message, "Email already exists.")
        XCTAssertFalse(form.finished)
        XCTAssertEqual(form.details.displayName, "Anna")
        await form.perform(.saveUser)
        XCTAssertEqual(form.message, "Change confirmed.")
        XCTAssertTrue(form.finished)
    }

    @MainActor
    func testCreateRequiresReceiptAndFreshRoleIDsForTheNewUser() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let id = LibraryFixtures.id(0x31)
        fixture.json.answer(permissions, try operatorRights(["users:read", "users:create", "users:manage_roles"]))
        fixture.json.answer("api/v1/roles", corpus: ClientCoreCorpus.adminRoles)
        let receipt = try answer(ClientCoreCorpus.adminUsers.body) { body in
            guard let person = (body["users"] as? [[String: Any]])?.first else {
                return XCTFail("Missing user fixture")
            }
            body = person
            body["id"] = id
            body["username"] = "visitor"
            body["display_name"] = "Visitor"
            body["is_active"] = true
        }
        fixture.json.answer(users, NativeResponse(status: 200, body: ClientCoreCorpus.adminUsers.body), receipt)
        let path = users + "/" + id + "/permissions"
        let unexpected = try answer(ClientCoreCorpus.accountPermissions.body) { body in
            body["user_id"] = id
            body["roles"] = []
        }
        fixture.json.answer(path, unexpected)
        let context = try await AdministrationContext(features: fixture.data.features)
        let fields = UserFields(displayName: "Visitor", email: nil, avatarUrl: nil, active: true)
        do {
            _ = try await context.create(username: "visitor", fields: fields, password: "fixture",
                                         roles: [LibraryFixtures.id(0xe2)])
            XCTFail("The new user did not receive the selected role")
        } catch AccountPageError.uncertain {}
        XCTAssertEqual(fixture.json.count(path), 1)
        XCTAssertEqual(fixture.json.requests.filter { $0.method == .post }.count, 1)
    }
}
