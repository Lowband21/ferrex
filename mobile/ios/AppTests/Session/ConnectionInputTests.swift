import XCTest
import FerrexConnectFfi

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
}
