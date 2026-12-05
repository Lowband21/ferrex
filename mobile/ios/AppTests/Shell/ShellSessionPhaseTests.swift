import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

final class ShellSessionPhaseTests: XCTestCase {
    /// Only a real withdrawal unbinds the shell; every transient state keeps it,
    /// so leaving the foreground never resets navigation to Home.
    func testOnlyAWithdrawnSessionSignsTheShellOut() {
        let server: ServerKey = ShellFixtures.server
        XCTAssertEqual(ShellSessionPhase(.noServer(nil)), .signedOut)
        XCTAssertEqual(ShellSessionPhase(.noServer(.resetConnection)), .signedOut)
        XCTAssertEqual(ShellSessionPhase(.signedOut(server: server, reason: .signedOut)), .signedOut)
        XCTAssertEqual(ShellSessionPhase(.signedOut(server: server, reason: .changedServer)), .signedOut)
        XCTAssertEqual(ShellSessionPhase(.expired(server: server)), .signedOut)
        XCTAssertEqual(ShellSessionPhase(.idle(server: server)), .pending)
        XCTAssertEqual(ShellSessionPhase(.connecting(server: nil)), .pending)
        XCTAssertEqual(ShellSessionPhase(.connecting(server: server)), .pending)
        XCTAssertEqual(ShellSessionPhase(.authenticating(server: server)), .pending)
        XCTAssertEqual(ShellSessionPhase(.failed(.backgrounded)), .pending)
        XCTAssertEqual(ShellSessionPhase(.failed(.networkUnavailable)), .pending)
        XCTAssertEqual(ShellSessionPhase(.failed(.secureStorageUnavailable)), .pending)
        XCTAssertEqual(ShellSessionPhase(.failed(.unavailable(server: server, cause: .unreachable, cachedContent: true,
                                                              retryAtUS: nil))), .pending)
    }

    /// A ready session binds the authority, the grant's server identity and its
    /// permitted libraries (UUIDs only, deduplicated); a renewal that changes only
    /// the grant's timestamps is the same scope, so following it is a no-op.
    @MainActor
    func testAReadySessionBecomesItsAccountScope() throws {
        let authority = Authority(account: "account-a", server: ShellFixtures.server, epoch: 4, corpusRevision: 7)
        func session(verifiedAt: String) -> NativeSessionIdentity {
            NativeSessionIdentity(
                authority: authority,
                access: AccessSnapshot(accountId: "account-a", serverId: "server-1", policyRevision: 1, corpusRevision: 7,
                                       permittedLibraryIds: [ShellFixtures.libraryA, "not-a-library",
                                                             ShellFixtures.libraryA.uppercased(), ShellFixtures.libraryB],
                                       verifiedAt: verifiedAt, expiresAt: "2026-12-06T00:00:00Z"),
                deviceID: UUID(), deviceSessionID: UUID())
        }
        let phase = ShellSessionPhase(.ready(session(verifiedAt: "2026-12-05T00:00:00Z")), loginGeneration: .known("login-1"))
        guard case .ready(let scope) = phase else { return XCTFail("A ready session is a ready phase") }
        XCTAssertEqual(scope.authority, authority)
        XCTAssertEqual(scope.serverID, "server-1")
        XCTAssertEqual(scope.permittedLibraries, [ShellFixtures.libraryA, ShellFixtures.libraryB])
        XCTAssertEqual(scope.identity, ShellIdentity(serverUrl: ShellFixtures.server, accountId: "account-a",
                                                     loginGeneration: "login-1", serverId: "server-1"))
        XCTAssertTrue(scope.storesState)
        XCTAssertEqual(ShellSessionPhase(.ready(session(verifiedAt: "2026-12-05T00:00:30Z")), loginGeneration: .known("login-1")),
                       phase)

        let unexposed = ShellAccountScope(session: session(verifiedAt: "2026-12-05T00:00:00Z"), loginGeneration: .unexposed)
        XCTAssertEqual(unexposed.identity.loginGeneration, "unexposed")
        let blank = ShellAccountScope(authority: authority, serverID: " ", loginGeneration: .known("login-1"),
                                      permittedLibraries: [])
        XCTAssertFalse(blank.storesState, "Rust would refuse to decode an envelope with a blank identity part")

        let store = ShellMemoryStore()
        let shell = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: nil)
        shell.follow(phase)
        XCTAssertEqual(shell.scope, scope)
        let revision = shell.revision
        let writes = store.writes
        shell.follow(ShellSessionPhase(.ready(session(verifiedAt: "2026-12-05T00:01:00Z")), loginGeneration: .known("login-1")))
        shell.follow(ShellSessionPhase(.failed(.backgrounded)))
        XCTAssertEqual(shell.revision, revision)
        XCTAssertEqual(store.writes, writes)
        shell.follow(ShellSessionPhase(.signedOut(server: ShellFixtures.server, reason: .signedOut)))
        XCTAssertNil(shell.scope)
    }
}
