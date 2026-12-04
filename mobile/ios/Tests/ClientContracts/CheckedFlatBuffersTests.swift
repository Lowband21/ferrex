import Foundation
import XCTest
import FlatBuffers
@testable import FerrexFoundation

final class CheckedFlatBuffersTests: XCTestCase {
    private func token(scope: Int8) -> Data {
        var builder = FlatBufferBuilder(initialSize: 128)
        let access = builder.create(string: "fixture-access")
        let refresh = builder.create(string: "fixture-refresh")
        let start = ferrex_auth_AuthToken.startAuthToken(&builder)
        ferrex_auth_AuthToken.add(accessToken: access, &builder)
        ferrex_auth_AuthToken.add(refreshToken: refresh, &builder)
        // Scope's schema slot is 16. Inject an unknown enum as a future server
        // would, rather than going through the known-value enum initializer.
        builder.add(element: scope, def: Int8(0), at: 16)
        let root = ferrex_auth_AuthToken.endAuthToken(&builder, start: start)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    func testUnknownScopeCannotBecomeFullAuthority() throws {
        XCTAssertEqual(try CheckedFlatBuffers.authToken(token(scope: 1)).scope, .playback)
        XCTAssertEqual(try CheckedFlatBuffers.authToken(token(scope: 0)).scope, .full)
        XCTAssertThrowsError(try CheckedFlatBuffers.authToken(token(scope: 99)))
    }

    func testMalformedOrOversizedCredentialBodiesFailBeforeFieldAccess() {
        XCTAssertThrowsError(try CheckedFlatBuffers.authToken(Data([0, 0, 0, 0])))
        XCTAssertThrowsError(try CheckedFlatBuffers.authToken(Data([255, 255, 255, 127])))
        XCTAssertThrowsError(try CheckedFlatBuffers.authToken(Data(repeating: 0, count: 1_048_577)))
        XCTAssertThrowsError(try CheckedFlatBuffers.authToken(token(scope: 1).prefix(12)))
    }
}
