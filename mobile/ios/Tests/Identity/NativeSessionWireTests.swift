import FlatBuffers
import Foundation
import XCTest
@testable import FerrexFoundation

final class NativeSessionWireTests: XCTestCase {
    private func credential(scope: ferrex_auth_SessionScope = .full, includeAccount: Bool = true,
                            expires: UInt32 = 300) -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        let access = builder.create(string: "fixture-access")
        let refresh = builder.create(string: "fixture-refresh")
        let id = ferrex_ids_Uuid(b0: 0, b1: 1, b2: 2, b3: 3, b4: 4, b5: 5, b6: 6, b7: 7,
                                b8: 8, b9: 9, b10: 10, b11: 11, b12: 12, b13: 13, b14: 14, b15: 15)
        let start = ferrex_auth_AuthToken.startAuthToken(&builder)
        ferrex_auth_AuthToken.add(accessToken: access, &builder)
        ferrex_auth_AuthToken.add(refreshToken: refresh, &builder)
        ferrex_auth_AuthToken.add(expiresIn: expires, &builder)
        ferrex_auth_AuthToken.add(sessionId: id, &builder)
        if includeAccount { ferrex_auth_AuthToken.add(userId: id, &builder) }
        ferrex_auth_AuthToken.add(scope: scope, &builder)
        let root = ferrex_auth_AuthToken.endAuthToken(&builder, start: start)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }
    func testAccountProjectionPreservesUUIDBytesAndRefusesPlaybackCredentials() throws {
        XCTAssertEqual(try NativeSessionCredential(credential()).account, "00010203-0405-0607-0809-0a0b0c0d0e0f")
        XCTAssertThrowsError(try NativeSessionCredential(credential(scope: .playback)))
        XCTAssertThrowsError(try NativeSessionCredential(credential(includeAccount: false)))
        XCTAssertThrowsError(try NativeSessionCredential(credential(expires: 0)))
    }
}
