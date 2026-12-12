#if os(iOS)
import AVFoundation
import Foundation
import FerrexConnectFfi
import XCTest
@testable import FerrexFoundation

@MainActor
final class NativeCollectionWritesTests: XCTestCase {
    private let collection = "aaaaaaaa-0000-4000-8000-000000000030"
    private let fixtureHash = "v1:" + String(repeating: "1", count: 64)

    private func edit(_ identity: NativeSessionIdentity) throws -> CollectionWrite {
        let id = UUID().journalID
        let observation: [String: Any] = [
            "definition_revision": 7, "ordered_membership_hash": fixtureHash, "member_count": 0,
            "live_version": NSNull(), "authority": [
                "server_id": identity.access.serverId, "policy_revision": identity.access.policyRevision,
                "corpus_revision": identity.access.corpusRevision
            ] as [String: Any]
        ]
        let body = try JSONSerialization.data(withJSONObject: [
            "schema_version": 1, "operation_id": id, "title": "Weekend",
            "expected": ["kind": "manual", "definition_revision": 7] as [String: Any],
            "expected_observation": observation, "duplicate_policy": NSNull(), "edits": [], "order": []
        ] as [String: Any], options: [.prettyPrinted, .sortedKeys])
        return CollectionWrite(kind: "save_edits", operation: id, collection: collection, body: body)
    }

    private func started(_ fixture: HintConnection, journal: JournalStore,
                         user: String = "alice") async throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, journalDirectory: journal.directory)
        try owner.start()
        try await owner.connect(input: "https://one.example")
        try await owner.login(username: user, password: "fixture")
        for _ in 0..<250 {
            if owner.session.state.identity != nil, owner.canBrowse { return owner }
            try await Task.sleep(for: .milliseconds(20))
        }
        owner.stop()
        throw NativeRequestError.notReady
    }

    func testPINSessionClearsReviewedProgressWithoutDeliveringFullLoginWork() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try await started(fixture, journal: journal)
        defer { owner.stop() }
        func ready(_ scope: NativeSessionScope) async throws -> NativeSessionIdentity {
            for _ in 0..<250 {
                if let login = owner.session.state.identity, login.scope == scope { return login }
                try await Task.sleep(for: .milliseconds(20))
            }
            throw NativeRequestError.notReady
        }
        try await owner.rememberDevice(password: "fixture")
        let full = try await ready(.full)
        let grant = try XCTUnwrap(owner.deviceGrant)
        let profile = NativePINProfile(grant: grant, username: "alice")
        try owner.savePIN(profile, grant: grant)
        try await owner.logout()

        // A full-login event was already on disk before PIN sign-in.
        let fullScope = try WriteScope(full)
        let event = WatchFixture.event()
        let operation = try event.operation(id: UUID(), previous: nil)
        let saved = try journal.enqueue(operation, in: fullScope)
        let challenge = EnrollmentFixture(grant: grant)
        fixture.api.deviceExchange = { [weak api = fixture.api] request in
            switch request.path {
            case "api/v1/auth/device/pin/challenge":
                let answer = try WatchFixture.json(["status": "success", "data": [
                    "challenge_id": challenge.challenge.deviceWireID, "expires_in_secs": 120,
                    "nonce": Data(repeating: 3, count: 32).base64EncodedString(), "pin_salt": challenge.salt]])
                return NativeExchange(body: answer.body, status: 200, headers: [:])
            case "api/v1/auth/device/pin":
                return try NativeExchange(body: XCTUnwrap(api).pinCredentials("alice"), status: 200, headers: [:])
            default: return nil
            }
        }
        try await owner.login(pin: "2580", profile: profile)
        let limited = try await ready(.playback)
        XCTAssertEqual(limited.deviceSessionID, full.deviceSessionID)
        XCTAssertNil(owner.writes.viewingBinding)
        await owner.progressWritten()
        XCTAssertTrue(fixture.begins.isEmpty)
        XCTAssertEqual(try journal.record(operation.id, in: fullScope), saved)

        let media = event.media
        let id = media.logical.journalID
        var calls = [String]()
        fixture.journalAnswer = { path, method, _ in
            calls.append(method + " " + path)
            if path == "api/v1/media/\(id)/progress" {
                return try WatchFixture.json(["status": "success", "data": [
                    "media_id": id, "position": 33, "duration": 100, "percentage": 33, "is_completed": false]])
            }
            return NativeResponse(status: 204)
        }
        let forbidden = try await owner.send(ManualWatch.query(media), retryAfterRotation: false)
        XCTAssertEqual(forbidden.status, 403)
        let target = try await owner.watchTarget(media, progress: .init(position: 33, duration: 100, completed: false),
                                                 for: limited)
        XCTAssertNil(target.isWatched)
        XCTAssertFalse(target.playbackPending)
        do {
            _ = try await owner.enqueueCollection(edit(limited), for: limited)
            XCTFail("A PIN login admitted a collection edit")
        } catch { XCTAssertEqual(error as? NativeRequestError, .notReady) }
        XCTAssertTrue(try journal.pending(CollectionAuthoring.name, in: WriteScope(limited)).isEmpty)
        let cleared = try await owner.enqueueWatch(.clearProgress, on: target, for: limited)
        XCTAssertEqual(cleared, .committed)
        XCTAssertEqual(calls, ["GET api/v1/media/\(id)/progress", "DELETE api/v1/watch/progress/\(id)"])
        XCTAssertEqual(try journal.record(operation.id, in: fullScope), saved)

        fixture.journalAnswer = nil
        try await owner.logout()
        try await owner.login(username: "alice", password: "fixture")
        let restored = try await ready(.full)
        XCTAssertEqual(try WriteScope(restored), fullScope)
        XCTAssertNotEqual(restored.loginGeneration, full.loginGeneration)
        // Isolate just the old login, even if device, registration and epoch
        // all match the new editor's identity.
        let stale = NativeSessionIdentity(authority: restored.authority, access: restored.access,
                                          deviceID: restored.deviceID, deviceSessionID: restored.deviceSessionID,
                                          loginGeneration: full.loginGeneration, scope: .full)
        do {
            _ = try await owner.enqueueCollection(edit(stale), for: stale)
            XCTFail("A retired editor admitted a new save on the restored grant")
        } catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        await owner.progressWritten()
        XCTAssertEqual(fixture.begins.map(\.command_id), [event.beginID.journalID])
        XCTAssertEqual(fixture.progressWrites.map(\.command_id), [operation.id.journalID])
        XCTAssertTrue(try journal.pending(OrdinaryViewing.name, in: fullScope).isEmpty)
    }

    func testPendingEditAndResolutionStayWithOriginalAccountAcrossRelaunch() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try await started(fixture, journal: journal)
        let alice = try XCTUnwrap(owner.session.state.identity)
        let original = try edit(alice)
        var submissions = [Data]()
        var checks = [String]()
        fixture.journalAnswer = { path, method, body in
            guard path.hasPrefix("api/v1/collections/") else { return nil }
            if method == "POST", path.hasSuffix("/edits") {
                submissions.append(try XCTUnwrap(body))
                return NativeResponse(status: 503)
            }
            checks.append(method + " " + path)
            return NativeResponse(status: 404)
        }
        let first = try await owner.enqueueCollection(original, for: alice)
        XCTAssertEqual(first, .unresolved)
        let scope = try WriteScope(alice)
        let saved = try XCTUnwrap(journal.pending(CollectionAuthoring.name, in: scope).first)
        try await owner.logout()
        owner.stop()
        checks.removeAll()

        do {
            let next = try await started(fixture, journal: journal, user: "bob")
            defer { next.stop() }
            let bob = try XCTUnwrap(next.session.state.identity)
            XCTAssertNotEqual(bob.account, alice.account)
            await next.progressWritten()
            let visible = try await next.pendingCollectionWrites(for: bob)
            XCTAssertTrue(visible.isEmpty)
            let result = try await next.collectionStatus(original.operation, for: bob)
            XCTAssertNil(result)
            do {
                _ = try await next.resolveCollection(original.operation, for: bob)
                XCTFail("Another account could resolve a saved edit")
            } catch { XCTAssertEqual(error as? JournalError, .invalidOperation) }
            do {
                _ = try await next.enqueueCollection(original, for: alice)
                XCTFail("An older editor could enqueue under the next login")
            } catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
            XCTAssertEqual(try journal.record(saved.operation.id, in: scope), saved)
            XCTAssertTrue(checks.isEmpty)
            try await next.logout()
        }

        let restored = try await started(fixture, journal: journal)
        defer { restored.stop() }
        let identity = try XCTUnwrap(restored.session.state.identity)
        XCTAssertEqual(try WriteScope(identity), scope)
        let pending = try await restored.pendingCollectionWrites(for: identity)
        XCTAssertEqual(pending.map(\.operation), [original.operation])
        XCTAssertEqual(pending.first?.body, original.body)
        XCTAssertEqual(submissions, [original.body])
    }

    func testSharedEditPlanIsDurableBeforeSubmitAndOnlyExplicitResolutionCanApplyTheRetainedRequest() async throws {
        let store = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try await started(fixture, journal: store)
        defer { owner.stop() }
        let identity = try XCTUnwrap(owner.session.state.identity)
        let scope = try WriteScope(identity)
        let edit = try edit(identity)
        let plan = try collectionWritePlan(command: edit, serverId: identity.access.serverId)
        var submitted = [Data]()
        var resolved = [Data]()
        var supported = false
        fixture.journalAnswer = { [collection, fixtureHash] path, method, body in
            if path == CollectionAuthoring.capabilities.path {
                XCTAssertEqual(method, "GET")
                return try WatchFixture.json(["status": "success", "data": [
                    "schema_version": 1, "terminal_operation_resolution_v1": supported
                ]])
            }
            guard path.hasPrefix("api/v1/collections/") else { return nil }
            if method == "GET" { return NativeResponse(status: 404) }
            XCTAssertEqual(method, "POST")
            let row = try XCTUnwrap(store.pending(CollectionAuthoring.name, in: scope).first)
            XCTAssertNotNil(row.checkpoint)
            XCTAssertEqual(try CollectionAuthoring.intent(row).body, edit.body)
            if path == "api/v1/collections/\(collection)/edits" {
                submitted.append(try XCTUnwrap(body))
                return NativeResponse(status: 503)
            }
            XCTAssertEqual(path, "api/v1/collections/authoring-operations/\(edit.operation)/resolve")
            resolved.append(try XCTUnwrap(body))
            let receipt: [String: Any] = [
                "schema_version": 1, "operation_id": edit.operation, "payload_hash": plan.payloadHash,
                "collection_id": collection, "base_revision": 7, "result_revision": 8, "definition_hash": fixtureHash,
                "membership_hash": fixtureHash, "member_count": 0, "outcomes": [], "available": true, "replayed": true
            ]
            return try WatchFixture.json(["status": "success", "data": [
                "schema_version": 1, "account_id": identity.access.accountId, "server_id": identity.access.serverId,
                "outcome": ["kind": "committed", "receipt": receipt] as [String: Any]
            ] as [String: Any]])
        }
        let first = try await owner.enqueueCollection(edit, for: identity)
        XCTAssertEqual(first, .unresolved)
        let duplicate = try await owner.enqueueCollection(edit, for: identity)
        XCTAssertEqual(duplicate, .unresolved)
        let pending = try await owner.pendingCollectionWrites(for: identity)
        XCTAssertEqual(pending.map(\.operation), [edit.operation])
        XCTAssertEqual(pending.first?.body, edit.body)
        XCTAssertEqual(submitted, [edit.body])
        let unsupported = try await owner.resolveCollection(edit.operation, for: identity)
        XCTAssertEqual(unsupported, .unresolved)
        XCTAssertTrue(resolved.isEmpty)
        supported = true
        let result = try await owner.resolveCollection(edit.operation, for: identity)
        XCTAssertEqual(result, .committed(collectionID: collection, revision: 8, available: true))
        XCTAssertEqual(resolved, [plan.resolveBody])
        let again = try await owner.collectionStatus(edit.operation, for: identity)
        XCTAssertEqual(again, result)
        XCTAssertEqual(submitted, [edit.body])
        XCTAssertTrue(try store.pending(CollectionAuthoring.name, in: scope).isEmpty)
    }
}
#endif
