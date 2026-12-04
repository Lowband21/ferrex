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
        await gate.entered()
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
        await gate.entered()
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

    func testFailedRevocationKeepsInMemorySessionRevoked() async throws {
        let store = MemorySecretStore()
        let vault = SessionVault(store: store)
        let ticket = await vault.begin(alice)
        try await vault.publish(old, for: ticket)
        store.fail(.unavailable(-25308))
        do { try await vault.revoke(ticket); XCTFail("write should fail") } catch {}
        do { _ = try await vault.credentials(for: ticket); XCTFail("revoked session survived") } catch {}
    }
}

private extension SessionVault {
    func beginAndRestore(_ scope: Scope) throws -> Credentials? {
        try restoredCandidate(for: begin(scope))
    }
}

private actor RefreshGate {
    private var continuation: CheckedContinuation<Void, Never>?
    private var enteredWaiter: CheckedContinuation<Void, Never>?
    private(set) var calls = 0
    func wait() async {
        calls += 1
        await withCheckedContinuation { continuation = $0; enteredWaiter?.resume(); enteredWaiter = nil }
    }
    func entered() async {
        if calls > 0 { return }
        await withCheckedContinuation { enteredWaiter = $0 }
    }
    func release() { continuation?.resume(); continuation = nil }
}
