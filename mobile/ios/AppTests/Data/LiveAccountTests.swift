import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class LiveAccountTests: XCTestCase {
    private func json(_ text: String) -> NativeResponse {
        NativeResponse(status: 200, body: Data(text.utf8))
    }

    private var person: String {
        """
        {"id":"\(CorpusSession.account)","username":"sample","display_name":"New name","is_active":true}
        """
    }

    private var profile: NativeResponse {
        json(#"{"status":"success","data":\#(person)}"#)
    }

    @MainActor
    func testProfileChangeReadsBackTheActualOwnerWithoutResendingTheChange() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let path = "api/v1/users/me"
        fixture.json.answer(path, json(person), profile, json(person), NativeResponse(status: 503, body: Data()))
        let result = try await fixture.data.features.save(displayName: "New name", password: nil)
        XCTAssertEqual(result, .saved(AccountProfile(username: "sample", displayName: "New name")))
        do {
            _ = try await fixture.data.features.save(displayName: "New name", password: nil)
            XCTFail("A failed read cannot confirm a change")
        } catch AccountPageError.uncertain {}
        XCTAssertEqual(fixture.json.paths(), [path, path, path, path])
        XCTAssertEqual(fixture.json.requests.map(\.method), [.put, .get, .put, .get])
        XCTAssertTrue(fixture.json.requests.allSatisfy { !$0.evidence.contains(.accessRefusal) })
    }

    @MainActor
    func testPlaybackLoginCanSetSubtitlesAndCannotManageThisAccount() async throws {
        let fixture = CorpusDataFixture()
        let login = CorpusSession.identity()
        let limited = NativeSessionIdentity(authority: login.authority, access: login.access, deviceID: login.deviceID,
                                            deviceSessionID: login.deviceSessionID, scope: .playback)
        await fixture.ready(limited)
        let paths = ["api/v1/users/me", "api/v1/users/me/permissions", "api/v1/users/me/preferences"]
        fixture.json.answer(paths[0], profile)
        fixture.json.answer(paths[1], corpus: ClientCoreCorpus.accountPermissions)
        fixture.json.answer(paths[2], corpus: ClientCoreCorpus.accountPreferences, ClientCoreCorpus.accountPreferences)
        let source = fixture.data.features
        let overview = try await source.overview()
        XCTAssertEqual(overview.username, "sample")
        XCTAssertEqual(overview.permissions, AccountPermissions())
        let mode = try await source.subtitleMode()
        XCTAssertEqual(mode, .on)
        let saved = try await source.setSubtitleMode(.on)
        XCTAssertEqual(saved, .on)
        do {
            _ = try await source.save(displayName: "New name", password: nil)
            XCTFail("Restricted login attempted a change")
        } catch {}
        do {
            _ = try await source.devices()
            XCTFail("Restricted login read a private device list")
        } catch {}
        XCTAssertEqual(fixture.json.paths(), paths + [paths[2]])
    }

    @MainActor
    func testRenameOfRevokedRegistrationChecksTheAllocatedLabelWithoutRestoringTrust() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let id = LibraryFixtures.id(0xd3)
        let source = fixture.data.features
        let client = try AccountContext(features: source).client
        let trustPath = try String(client.trusted().path.dropFirst())
        let listPath = try String(client.devices().path.dropFirst())
        fixture.json.answer(trustPath, json(#"{"status":"success","data":[{"device_id":"\#(id)","is_current":false}]}"#))
        func listing(_ name: String, status: String = "revoked") throws -> NativeResponse {
            let object = try JSONSerialization.jsonObject(with: ClientCoreCorpus.accountDevices.body)
            var root = try XCTUnwrap(object as? [String: Any])
            var rows = try XCTUnwrap(root["data"] as? [[String: Any]])
            let index = try XCTUnwrap(rows.firstIndex { $0["id"] as? String == id })
            rows[index]["status"] = status
            rows[index]["name"] = name
            root["data"] = rows
            return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
        }
        let receipt = json(#"{"status":"success","data":{"device_id":"\#(id)","device_name":"Living room (2)"}}"#)
        let before = try listing("Office")
        let after = try listing("Living room (2)")
        fixture.json.answer(listPath, before, receipt, after)
        try await source.rename(device: id, to: "Living room")
        let devices = try await source.devices()
        let renamed = try XCTUnwrap(devices.first { $0.id == id })
        XCTAssertEqual(renamed.name, "Living room (2)")
        XCTAssertTrue(renamed.revoked)
        XCTAssertFalse(renamed.remembered)
        do {
            try await source.removeAccess(device: id)
            XCTFail("A revoked registration cannot be revoked again")
        } catch AccountPageError.refused {}
        do {
            try await source.forgetTrust(device: id)
            XCTFail("A revoked registration cannot have remembered trust")
        } catch AccountPageError.refused {}
        XCTAssertEqual(fixture.json.requests.filter { $0.method != .get }.map(\.method), [.patch])
        for changed in [try listing("Other"), try listing("Living room (2)", status: "trusted")] {
            fixture.json.answer(listPath, before, receipt, changed)
            do {
                try await source.rename(device: id, to: "Living room")
                XCTFail("A different label or changed access cannot confirm the rename")
            } catch AccountPageError.uncertain {}
        }
        XCTAssertEqual(fixture.json.requests.filter { $0.method == .patch }.count, 3)
    }

    @MainActor
    func testPermanentRemovalNeedsTheRegistrationToDisappearAndCannotReplayAMissingTarget() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let id = LibraryFixtures.id(0xd3)
        let source = fixture.data.features
        let client = try AccountContext(features: source).client
        let trustPath = try String(client.trusted().path.dropFirst())
        let listPath = try String(client.devices().path.dropFirst())
        let removePath = "api/v1/auth/device/remove"
        let empty = json(#"{"status":"success","data":[]}"#)
        let object = try JSONSerialization.jsonObject(with: ClientCoreCorpus.accountDevices.body)
        var root = try XCTUnwrap(object as? [String: Any])
        var rows = try XCTUnwrap(root["data"] as? [[String: Any]])
        let index = try XCTUnwrap(rows.firstIndex { $0["id"] as? String == id })
        rows[index]["status"] = "revoked"
        root["data"] = rows
        let revoked = NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
        rows.remove(at: index)
        root["data"] = rows
        let removed = NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
        fixture.json.answer(trustPath, empty)
        fixture.json.answer(listPath, revoked, revoked, revoked, removed)
        fixture.json.answer(removePath, json(#"{"status":"success","data":null}"#))
        do {
            try await source.removeDevice(device: id)
            XCTFail("Revocation alone cannot confirm removal")
        } catch AccountPageError.uncertain {}
        try await source.removeDevice(device: id)
        do {
            try await source.removeDevice(device: id)
            XCTFail("A missing registration must not be removed again")
        } catch AccountPageError.refused {}
        XCTAssertEqual(fixture.json.requests.filter { $0.path == removePath }.map(\.method), [.post, .post])
    }

    @MainActor
    func testRemovalOfCurrentRegistrationDoesNotReadWithTheRetiredSession() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let source = fixture.data.features
        let client = try AccountContext(features: source).client
        let trust = try String(client.trusted().path.dropFirst())
        let list = try String(client.devices().path.dropFirst())
        let remove = "api/v1/auth/device/remove"
        fixture.json.answer(trust, json(#"{"status":"success","data":[]}"#))
        fixture.json.answer(list, corpus: ClientCoreCorpus.accountDevices)
        fixture.json.answer(remove, json(#"{"status":"success","data":null}"#))
        try await source.removeDevice(device: LibraryFixtures.id(0xd2))
        XCTAssertEqual(fixture.json.paths(), [trust, list, remove])
    }

    @MainActor
    func testDeviceTrustUsesExactRegistrationAndDoesNotWriteForAMissingTarget() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let id = LibraryFixtures.id(0xd2)
        let trusted = json(#"{"status":"success","data":[{"device_id":"\#(id)","is_current":true}]}"#)
        let client = try AccountContext(features: fixture.data.features).client
        let trustPath = try String(client.trusted().path.dropFirst())
        let listPath = try String(client.devices().path.dropFirst())
        fixture.json.answer(trustPath, trusted, trusted)
        fixture.json.answer(listPath, corpus: ClientCoreCorpus.accountDevices, ClientCoreCorpus.accountDevices)
        let rows = try await fixture.data.features.devices()
        XCTAssertEqual(rows.filter(\.remembered).map(\.id), [id])
        XCTAssertEqual(Set(rows.map(\.name)).count, 1)
        do {
            try await fixture.data.features.removeAccess(device: LibraryFixtures.id(42))
            XCTFail("Sent a removal for a missing registration")
        } catch AccountPageError.refused {}
        XCTAssertEqual(fixture.json.paths(), [trustPath, listPath, trustPath, listPath])
    }

    @MainActor
    func testSignOutVerifiesTheSpecificSessionAndNeverUsesARegistrationID() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let session = LibraryFixtures.id(0xafe)
        let path = "api/v1/users/sessions"
        let row = json("""
            [{"id":"\(session)","user_id":"\(CorpusSession.account)","device_name":"Tablet","last_active":1700000000}]
            """)
        fixture.json.answer(path, row, json("[]"))
        fixture.json.answer(path + "/" + session, NativeResponse(status: 204, body: Data()))
        try await fixture.data.features.signOut(signIn: session)
        XCTAssertEqual(fixture.json.paths(), [path, path + "/" + session, path])
        XCTAssertEqual(fixture.json.requests.map(\.method), [.get, .delete, .get])
    }

    @MainActor
    func testPermissionRefusalAndAccountReplacementCannotPublishTheOldMenu() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let path = "api/v1/users/me/permissions"
        fixture.json.answer("api/v1/users/me", profile, profile)
        fixture.json.answer(path, NativeResponse(status: 403, body: Data()),
                            NativeResponse(status: 200, body: ClientCoreCorpus.accountPermissions.body))
        do {
            _ = try await fixture.data.features.overview()
            XCTFail("A refusal must withdraw any old permissions")
        } catch AccountServiceError.denied {}
        let old = try AccountContext(features: fixture.data.features)
        fixture.data.follow(.ready(CorpusSession.identity(policy: 8)))
        do {
            _ = try await old.rights()
            XCTFail("A previous account context must not send")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.count(path), 1)
    }

    @MainActor
    func testStalePageConfirmationsAreRejectedBeforeCallingTheService() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        var visit = true
        let page = AccountProfilePage(source: fixture.data.features) { visit }
        fixture.json.answer("api/v1/users/me", profile)
        await page.reload()
        page.displayName = "Another name"
        XCTAssertTrue(page.canSave)
        visit = false
        await page.save()
        await page.reload()
        XCTAssertEqual(fixture.json.paths(), ["api/v1/users/me"])
    }
}
