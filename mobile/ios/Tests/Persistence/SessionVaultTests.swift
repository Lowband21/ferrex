import Foundation
import XCTest
@testable import FerrexFoundation

final class MemorySecretStore: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String: Data] = [:]
    private var failure: SecretStoreError?
    func fail(_ value: SecretStoreError?) { lock.lock(); defer { lock.unlock() }; failure = value }
    func corruptAll() { lock.lock(); defer { lock.unlock() }; for key in items.keys { items[key] = Data([0xff]) } }
    func read(_ key: String) throws -> Data? {
        lock.lock(); defer { lock.unlock() }
        if let failure { throw failure }; return items[key]
    }
    func insert(_ data: Data, for key: String) throws {
        lock.lock(); defer { lock.unlock() }
        if let failure { throw failure }
        if items[key] != nil { throw SecretStoreError.duplicate }; items[key] = data
    }
    func replace(_ data: Data, for key: String) throws {
        lock.lock(); defer { lock.unlock() }
        if let failure { throw failure }; items[key] = data
    }
}

final class SessionVaultTests: XCTestCase {
    private let alice = SessionVault.Scope(server: "server-a", account: "alice")
    private let bob = SessionVault.Scope(server: "server-a", account: "bob")
    private let old = SessionVault.Credentials(bytes: Data("old pair".utf8))
    private let new = SessionVault.Credentials(bytes: Data("new pair".utf8))

    func testFailedPublicationAndStaleLoginNeverExposeCredentials() async throws {
        let store = MemorySecretStore()
        let vault = SessionVault(store: store)
        let first = await vault.begin(alice)
        store.fail(.unavailable(-25308)) // errSecInteractionNotAllowed
        do { try await vault.publish(old, for: first); XCTFail("write succeeded") } catch {}
        do { _ = try await vault.credentials(for: first); XCTFail("failed write published") } catch {}
        store.fail(nil)
        let second = await vault.begin(bob)
        do { try await vault.publish(old, for: first); XCTFail("stale login published") } catch {}
        try await vault.publish(new, for: second)
        let actual = try await vault.credentials(for: second)
        XCTAssertEqual(actual, new)
        let firstCandidate = try await SessionVault(store: store).beginAndRestore(alice)
        XCTAssertNil(firstCandidate)
    }

    func testRelaunchRestoresPendingButNeverPublishesUntilValidated() async throws {
        let store = MemorySecretStore()
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        let operation = SessionVault.PendingOperation(id: UUID(), payload: Data("mutation".utf8))
        try await vault.enqueue(operation, for: ticket)
        let nextProcess = SessionVault(store: store)
        let next = await nextProcess.begin(alice)
        let candidate = try await nextProcess.restoredCandidate(for: next)
        XCTAssertEqual(candidate, old)
        do { _ = try await nextProcess.credentials(for: next); XCTFail("restore granted session") } catch {}
        try await nextProcess.publish(new, for: next)
        let pending = try await nextProcess.pending(for: next)
        XCTAssertEqual(pending, [operation])
        try await nextProcess.revoke(next)
        let afterRevoke = try await SessionVault(store: store).beginAndRestore(alice)
        XCTAssertNil(afterRevoke)
    }

    func testRefreshIsSingleFlightAndCannotPublishAfterSwitch() async throws {
        let vault = SessionVault(store: MemorySecretStore())
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        let rejected = old
        let gate = RefreshGate()
        let rotated = new
        let first = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in await gate.wait(); return rotated } }
        try await gate.entered()
        let joined = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in XCTFail("second refresh ran"); return rotated } }
        // Switching is synchronous inside the vault even if transport ignores cancellation.
        _ = await vault.begin(bob)
        await gate.release()
        do { _ = try await first.value; XCTFail("stale refresh published") } catch {}
        do { _ = try await joined.value; XCTFail("old waiter received credentials") } catch {}
        let calls = await gate.calls
        XCTAssertEqual(calls, 1)
    }

    func testConcurrentRefreshWaitersShareOneDurableRotation() async throws {
        let vault = SessionVault(store: MemorySecretStore())
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        let rejected = old
        let gate = RefreshGate()
        let rotated = new
        let first = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in await gate.wait(); return rotated } }
        try await gate.entered()
        let second = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in XCTFail("second rotation"); return rotated } }
        // Give the second waiter a scheduling window while transport is held.
        try await Task.sleep(nanoseconds: 50_000_000)
        await gate.release()
        let a = try await first.value
        let b = try await second.value
        XCTAssertEqual(a, rotated)
        XCTAssertEqual(b, rotated)
        let published = try await vault.credentials(for: ticket)
        XCTAssertEqual(published, rotated)
    }

    func testRestoredCandidateRefreshPublishesOnlyAfterValidatedDurableRotation() async throws {
        let store = MemorySecretStore()
        let original = SessionVault(store: store)
        let previous = await original.begin(alice)
        try await original.publish(old, for: previous)
        let mutation = SessionVault.PendingOperation(id: UUID(), payload: Data("pending".utf8))
        try await original.enqueue(mutation, for: previous)
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        let rejected = old
        let rotated = new
        let gate = RefreshGate()
        defer { Task { await gate.release() } }
        let pending = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in await gate.wait(); return rotated } }
        try await gate.entered()
        do { _ = try await vault.credentials(for: ticket); XCTFail("unvalidated restored token was exposed") } catch {}
        do { try await vault.publish(rejected, for: ticket); XCTFail("old validation overtook pending rotation") } catch {}
        await gate.release()
        let result = try await pending.value
        XCTAssertEqual(result, rotated)
        let published = try await vault.credentials(for: ticket)
        let retained = try await vault.pending(for: ticket)
        XCTAssertEqual(published, rotated)
        XCTAssertEqual(retained, [mutation])
        let durable = try await SessionVault(store: store).beginAndRestore(alice)
        XCTAssertEqual(durable, rotated)
    }

    func testRestoredRefreshFailureCannotExposeCandidateOrUndurableReplacement() async throws {
        let store = MemorySecretStore()
        let original = SessionVault(store: store)
        let previous = await original.begin(alice)
        try await original.publish(old, for: previous)
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        do {
            _ = try await vault.refresh(for: ticket, rejected: old) { _ in throw SessionVault.Failure.signedOut }
            XCTFail("refused server refresh succeeded")
        } catch {}
        do { _ = try await vault.credentials(for: ticket); XCTFail("refused candidate was published") } catch {}
        let rotated = new
        do {
            _ = try await vault.refresh(for: ticket, rejected: old) { _ in
                store.fail(.unavailable(-25308))
                return rotated
            }
            XCTFail("failed storage published rotation")
        } catch {}
        store.fail(nil)
        do { _ = try await vault.credentials(for: ticket); XCTFail("undurable replacement was published") } catch {}
        let durable = try await vault.restoredCandidate(for: ticket)
        XCTAssertEqual(durable, old)
    }

    func testLateRestoredRefreshCannotPublishIntoNewAccount() async throws {
        let store = MemorySecretStore()
        let original = SessionVault(store: store)
        let previous = await original.begin(alice)
        try await original.publish(old, for: previous)
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        let rejected = old
        let rotated = new
        let gate = RefreshGate()
        defer { Task { await gate.release() } }
        let pending = Task { try await vault.refresh(for: ticket, rejected: rejected) { _ in await gate.wait(); return rotated } }
        try await gate.entered()
        let replacement = await vault.begin(bob)
        try await vault.publish(rotated, for: replacement)
        await gate.release()
        do { _ = try await pending.value; XCTFail("old restored rotation crossed account switch") } catch {}
        let current = try await vault.credentials(for: replacement)
        XCTAssertEqual(current, rotated)
        let aliceCandidate = try await SessionVault(store: store).beginAndRestore(alice)
        XCTAssertEqual(aliceCandidate, old)
    }

    func testLateUnauthorizedDoesNotRotateReplacementAgain() async throws {
        let vault = SessionVault(store: MemorySecretStore())
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        let rotated = new
        _ = try await vault.refresh(for: ticket, rejected: old) { _ in rotated }
        let result = try await vault.refresh(for: ticket, rejected: old) { _ in
            XCTFail("late 401 rotated the new token")
            return rotated
        }
        XCTAssertEqual(result, rotated)
    }

    func testUnfinishedSignOutIsScopedAndSettledBeforeAnotherLoginPublishes() async throws {
        let store = MemorySecretStore()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let vault = SessionVault(store: store, removalDirectory: directory)
        let other = await vault.begin(bob)
        try await vault.publish(new, for: other)
        let login = await vault.begin(alice)
        try await vault.publish(old, for: login)
        try await vault.enqueue(.init(id: UUID(), payload: Data("retired".utf8)), for: login)
        store.fail(.unavailable(-25308))
        do { try await vault.revoke(login); XCTFail("Expected storage failure") }
        catch { XCTAssertEqual(error as? SecretStoreError, .unavailable(-25308)) }

        store.fail(nil)
        let restarted = SessionVault(store: store, removalDirectory: directory)
        let unaffected = try await restarted.beginAndRestore(bob)
        XCTAssertEqual(unaffected, new)
        let markers = try FileManager.default.contentsOfDirectory(atPath: directory.path)
        XCTAssertEqual(markers.count, 1)
        let fresh = await restarted.begin(alice)
        try await restarted.publish(new, for: fresh)
        let pending = try await restarted.pending(for: fresh)
        XCTAssertTrue(pending.isEmpty)
        XCTAssertTrue(try FileManager.default.contentsOfDirectory(atPath: directory.path).isEmpty)
        let again = SessionVault(store: store, removalDirectory: directory)
        let current = try await again.beginAndRestore(alice)
        XCTAssertEqual(current, new)
    }

    func testLegacyRecordGainsRemovalProtectionWhenRotatedBeforePublication() async throws {
        let store = MemorySecretStore()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        // The old vault did not write a marker name into the credential record.
        let legacy = SessionVault(store: store)
        let ticket = await legacy.begin(alice)
        try await legacy.publish(old, for: ticket)
        let vault = SessionVault(store: store, removalDirectory: directory)
        let restored = await vault.begin(alice)
        let replacement = new
        _ = try await vault.refresh(for: restored, rejected: old) { _ in replacement }
        store.fail(.unavailable(-25308))
        do { try await vault.revoke(restored); XCTFail("Expected storage failure") } catch {}
        store.fail(nil)
        let next = SessionVault(store: store, removalDirectory: directory)
        let result = try await next.beginAndRestore(alice)
        XCTAssertNil(result)
    }

    func testFailedRevocationKeepsInMemorySessionRevoked() async throws {
        let store = MemorySecretStore()
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        store.fail(.unavailable(-25308))
        do { try await vault.revoke(ticket); XCTFail("write should fail") } catch {}
        do { _ = try await vault.credentials(for: ticket); XCTFail("revoked session survived") } catch {}
        store.fail(nil)
        let recovered = try await vault.beginAndRestore(alice)
        XCTAssertTrue(recovered == nil, "A storage retry must finish sign-out before reading the old login")
        let restarted = try await SessionVault(store: store).beginAndRestore(alice)
        XCTAssertTrue(restarted == nil, "The retired login survived the storage retry")
    }
}

private extension SessionVault {
    func beginAndRestore(_ scope: Scope) throws -> Credentials? {
        try restoredCandidate(for: begin(scope))
    }
}

private actor RefreshGate {
    private var continuation: CheckedContinuation<Void, Never>?
    private(set) var calls = 0
    func wait() async {
        calls += 1
        await withCheckedContinuation { continuation = $0 }
    }
    func entered() async throws {
        for _ in 0..<250 {
            if calls > 0 { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw SessionVault.Failure.stale
    }
    func release() { continuation?.resume(); continuation = nil }
}

extension SessionVaultTests {
    func testSavedMediaRequiresTheSameFullLoginAndVerifiedServerAcrossRestoration() async throws {
        let store = MemorySecretStore()
        let vault = SessionVault(store: store)
        let server = UUID().uuidString.lowercased()
        let account = UUID().uuidString.lowercased()
        let scope = SessionVault.Scope(server: server, account: account)
        let device = UUID()
        func response() -> Data {
            Data("""
            {"status":"success","data":{"scope":"full","access_token":"test","refresh_token":"rotate",
             "expires_in":7200,"user_id":"\(account)","session_id":"\(UUID())","device_session_id":"\(device)"}}
            """.utf8)
        }
        let first = try NativeSessionCredential(deviceLogin: response())
        let ticket = await vault.begin(scope)
        let credentials = try SessionVault.Credentials(bytes: first.encoded())
        try await vault.publish(credentials, for: ticket)
        let missing = try await vault.savedLogin(scope: scope)
        XCTAssertNil(missing)
        let stale = try await vault.savedLogin(scope: scope, createFor: server, generation: UUID())
        XCTAssertNil(stale)
        let key = try await vault.savedLogin(scope: scope, createFor: server, generation: first.loginGeneration)
        let installation = try XCTUnwrap(key).id
        let replacement = try NativeSessionCredential(refreshed: response(), replacing: first)
        let rotated = try SessionVault.Credentials(bytes: replacement.encoded())
        _ = try await vault.refresh(for: ticket, rejected: credentials, using: { _ in rotated })
        let next = SessionVault(store: store)
        let restored = try await next.savedLogin(scope: scope)
        XCTAssertEqual(installation, restored?.id)
        do {
            _ = try await next.savedLogin(scope: scope, createFor: UUID().uuidString, generation: first.loginGeneration)
            XCTFail("A download key was returned for a different server")
        } catch SessionVault.Failure.stale {}
        let secondTicket = await next.begin(scope)
        let second = try NativeSessionCredential(deviceLogin: response())
        try await next.publish(.init(bytes: second.encoded()), for: secondTicket)
        let after = try await next.savedLogin(scope: scope)
        XCTAssertNil(after)
        let fresh = try await next.savedLogin(scope: scope, createFor: server, generation: second.loginGeneration)
        XCTAssertNotEqual(try XCTUnwrap(fresh).id, installation)
        try await next.revoke(secondTicket)
        let revoked = try await SessionVault(store: store).savedLogin(scope: scope)
        XCTAssertNil(revoked)
    }
}
