import XCTest
import FerrexConnectFfi
import FerrexFoundation
@testable import FerrexClient

final class ConnectionInputTests: XCTestCase {
    /// Connection input is validated offline by the shared parser, with typed
    /// errors, as the connection screen will use it.
    func testServerAddressParsesOfflineAndInvalidInputIsTyped() throws {
        let profile = try connectionProfile(input: "https://ferrex.example")
        XCTAssertFalse(profile.direct)
        XCTAssertFalse(profile.identity.isEmpty)
        XCTAssertFalse(isDirectoryConnectionLink(input: "https://ferrex.example"))
        XCTAssertThrowsError(try connectionProfile(input: "not a connection")) { error in
            guard case ConnectError.InvalidProfile = error else {
                return XCTFail("Expected a typed invalid-profile error")
            }
        }
    }

    /// HTTPS addresses (normalized by Rust), direct links and directory code
    /// links are accepted; a code link is recognized before it could pass as a
    /// plain HTTPS address.
    func testValidationAcceptsHTTPSDirectAndCodeLinks() throws {
        XCTAssertEqual(try SessionConnectionInput.validate("  https://ferrex.example/  ").get(),
                       .address(endpoint: "https://ferrex.example", identity: "https://ferrex.example"))
        XCTAssertEqual(try SessionConnectionInput.validate("https://ferrex.example:8443/api/v1").get(),
                       .address(endpoint: "https://ferrex.example:8443", identity: "https://ferrex.example:8443"))
        guard case .direct(let endpoint, let identity) = try SessionConnectionInput.validate(SessionFixtures.directLink()).get() else {
            return XCTFail("A direct connection link is a direct input")
        }
        XCTAssertTrue(endpoint.hasPrefix("ferrex://connect/v1/"))
        XCTAssertEqual(identity, SessionFixtures.directServer)
        let code = "https://directory.example/ferrex-connect/join/ABCDEFGHJK"
        XCTAssertNoThrow(try connectionProfile(input: code), "a code link also parses as an address")
        XCTAssertEqual(try SessionConnectionInput.validate(code).get(), .connectionCode(link: code))
    }

    /// Unusable text is refused with a typed problem before the owner sees it;
    /// plain HTTP (and a schemeless host, which Rust reads as HTTP) comes with
    /// the HTTPS form to use instead.
    func testValidationRefusesWithTypedProblems() {
        let invalid: [String] = ["", "   ", "not a connection", "ftp://ferrex.example", "ferrex://connect/v1/!!",
                                 "https://user:secret@ferrex.example"]
        for text in invalid {
            XCTAssertEqual(problem(text), .connection(.invalidAddress), text)
        }
        XCTAssertEqual(problem("http://ferrex.example"), .insecureAddress(suggestion: "https://ferrex.example"))
        XCTAssertEqual(problem("ferrex.example"), .insecureAddress(suggestion: "https://ferrex.example"))
        XCTAssertEqual(problem("HTTP://ferrex.example:8080"), .insecureAddress(suggestion: "https://ferrex.example:8080"))
        XCTAssertNil(SessionConnectionInput.httpsSuggestion(for: "ftp://ferrex.example"))
    }

    /// One table maps the shared parser's errors to typed failures, as
    /// FerrexFoundation classifies a dial; every failure has its own copy.
    func testConnectErrorsMapToTypedFailuresWithCopy() {
        let mapped: [(ConnectError, NativeConnectionFailure)] = [
            (.InvalidProfile(detail: "Enter a valid server address"), .invalidAddress),
            (.CodeUnavailable, .codeUnavailable), (.NoDirectRoute, .noDirectRoute),
            (.IdentityMismatch, .identityMismatch), (.RuntimeUnavailable, .directUnavailable),
            (.Unavailable, .directUnavailable), (.Closed, .directUnavailable),
        ]
        for (error, failure) in mapped {
            XCTAssertEqual(SessionConnectionProblem.failure(for: error), failure, "\(error)")
        }
        XCTAssertEqual(SessionConnectionProblem.failure(forAny: CancellationError()), .unreachable)
        let failures: [NativeConnectionFailure] = [.invalidAddress, .insecureAddress, .codeUnavailable, .noDirectRoute,
                                                   .identityMismatch, .directUnavailable, .unreachable]
        let copy = failures.map(SessionConnectionProblem.message(for:))
        XCTAssertEqual(Set(copy).count, failures.count, "every failure reads differently")
        XCTAssertFalse(copy.contains { $0.isEmpty })
    }

    /// What the owner's published connect failure shows on the connection
    /// screen; a problem already translated passes through, and a cancelled
    /// or superseded attempt is no longer current.
    func testConnectFailuresMapToProblems() {
        XCTAssertEqual(SessionConnectionProblem(NativeSessionFailure.connection(.noDirectRoute)),
                       .connection(.noDirectRoute))
        XCTAssertEqual(SessionConnectionProblem(NativeSessionFailure.connection(.insecureAddress)),
                       .insecureAddress(suggestion: nil))
        XCTAssertEqual(SessionConnectionProblem(NativeSessionFailure.secureStorageUnavailable), .secureStorageUnavailable)
        XCTAssertEqual(SessionConnectionProblem(NativeSessionFailure.backgrounded), .notCurrent)
        XCTAssertEqual(SessionConnectionProblem(connectError: SessionConnectionProblem.connection(.identityMismatch)),
                       .connection(.identityMismatch))
        XCTAssertEqual(SessionConnectionProblem(connectError: CancellationError()), .notCurrent)
        XCTAssertEqual(SessionConnectionProblem.alreadyCurrent.message, "Ferrex already uses this server.")
    }

    /// Servers read by address or direct id; only an HTTPS identity can be put
    /// back into the connection field.
    func testServerLabelsAndEnterableServers() {
        XCTAssertEqual(SessionServerLabel.text(for: "https://ferrex.example:8443"), "ferrex.example:8443")
        XCTAssertEqual(SessionServerLabel.text(for: SessionFixtures.directServer),
                       "Direct server 00000000-0000-4000-8000-000000000001")
        XCTAssertEqual(SessionServerLabel.text(for: "something else"), "something else")
        XCTAssertEqual(SessionServerLabel.enterable("https://ferrex.example"), "https://ferrex.example")
        XCTAssertNil(SessionServerLabel.enterable(SessionFixtures.directServer))
        XCTAssertNil(SessionServerLabel.enterable(nil))
    }

    private func problem(_ text: String) -> SessionConnectionProblem? {
        guard case .failure(let problem) = SessionConnectionInput.validate(text) else { return nil }
        return problem
    }
}
