import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

/// This bundle uses FerrexClient's one copy of FerrexFoundation and the FFI
/// modules; scripts/project.py does not link them into it a second time. So
/// an error that test code builds has the same type that FerrexClient's typed
/// catches and casts name. With a second copy linked, each error below would
/// miss its typed case and come out as that translator's fallback, and every
/// expectation here differs from the fallback.
final class TestBundleLinkageTests: XCTestCase {
    /// LibrarySyncTransport's typed catch (fallback: "Network unavailable").
    @MainActor
    func testARequestErrorTestCodeThrowsReachesTheTransportsTypedCatch() async throws {
        let server = FakeLibraryServer()
        server.errors["api/v1/libraries"] = .tooLarge
        let answer = try await server.transport().fetchLibraries()
        XCTAssertEqual(answer, .failure(.oversized("The server's answer was larger than the session accepts")))
    }

    /// Every FerrexFoundation and FerrexConnectFfi error that the session's
    /// translators (SessionConnectionInput, SessionSignInProblem) cast to.
    func testSessionErrorsTestCodeThrowsReachTheTranslatorsTypedCases() {
        // Fallback: .notCurrent.
        let connect: [(any Error, SessionConnectionProblem)] = [
            (NativeSessionFailure.connection(.noDirectRoute), .connection(.noDirectRoute)),
            (ConnectError.IdentityMismatch, .connection(.identityMismatch)),
            (SessionVault.Failure.corrupt, .secureStorageUnavailable),
            (SecretStoreError.unavailable(-25308), .secureStorageUnavailable),
        ]
        for (error, expected) in connect {
            XCTAssertEqual(SessionConnectionProblem(connectError: error), expected, "connect: \(error)")
        }
        // Fallback: .unreachable.
        XCTAssertEqual(SessionConnectionProblem.failure(forAny: ConnectError.CodeUnavailable), .codeUnavailable)
        // Fallback: .notCurrent.
        let signIn: [(any Error, SessionSignInProblem)] = [
            (NativeSignInFailure.refused(status: 401), .refused(status: 401)),
            (NativeSessionFailure.secureStorageUnavailable, .secureStorageUnavailable),
            (SessionVault.Failure.corrupt, .secureStorageUnavailable),
            (SecretStoreError.corrupt, .secureStorageUnavailable),
        ]
        for (error, expected) in signIn {
            XCTAssertEqual(SessionSignInProblem(signInError: error), expected, "sign-in: \(error)")
        }
        // Fallback: .serverUnconfirmed.
        let signOut: [(any Error, SessionSignOutProblem)] = [
            (SecretStoreError.corrupt, .secureStorageUnavailable),
            (SessionVault.Failure.stale, .notCurrent),
            (PlaybackTransportError.staleAuthority, .notCurrent),
        ]
        for (error, expected) in signOut {
            XCTAssertEqual(SessionSignOutProblem(signOutError: error), expected, "sign-out: \(error)")
        }
    }
}
