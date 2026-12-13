import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class FeatureScopeTests: XCTestCase {
    @MainActor
    func testChangingOnlyLoginScopeInvalidatesReadsAndBlocksFullAccessRequests() async throws {
        let fixture = CorpusDataFixture()
        let owner = CorpusSession.identity()
        await fixture.ready(owner)
        let data = fixture.data
        let before = try XCTUnwrap(data.featureSession)
        let playback = NativeSessionIdentity(authority: owner.authority, access: owner.access, deviceID: owner.deviceID,
                                             deviceSessionID: owner.deviceSessionID, loginGeneration: owner.loginGeneration,
                                             scope: .playback)
        data.follow(.ready(playback))
        let current = try XCTUnwrap(data.featureSession)
        XCTAssertFalse(current.fullAccess)
        XCTAssertNotEqual(current, before)
        XCTAssertThrowsError(try data.requireCurrent(before))
        XCTAssertThrowsError(try data.features.verified(owner))
        XCTAssertThrowsError(try data.features.writer(for: current))
        let search = LiveSearch(data: data)
        await search.prepareDiscovery()
        XCTAssertFalse(search.supportsDiscovery)
        XCTAssertTrue(fixture.json.paths().isEmpty)
        let full = ShellAccountScope(session: owner, loginGeneration: .unexposed)
        let limited = ShellAccountScope(session: playback, loginGeneration: .unexposed)
        XCTAssertFalse(full.hasSameAccess(as: limited))
        XCTAssertNotEqual(full.navigationBinding(Data([1])), limited.navigationBinding(Data([1])))
        data.follow(.ready(owner))
        XCTAssertTrue(try XCTUnwrap(data.featureSession).fullAccess)
        XCTAssertThrowsError(try data.requireCurrent(current))
    }
}
