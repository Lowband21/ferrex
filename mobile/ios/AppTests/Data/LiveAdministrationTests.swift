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
        fixture.json.answer(permissions, try operatorRights(["users:read"]))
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
