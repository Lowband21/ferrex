import Foundation
import XCTest
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient

final class FeatureScopeTests: XCTestCase {
    @MainActor
    func testMixedAuthorityAndAccessCannotIssueAReferenceOrAnAccountRequest() async throws {
        let fixture = CorpusDataFixture()
        let owner = CorpusSession.identity()
        for authority in [
            Authority(account: LibraryFixtures.id(7), server: owner.server, epoch: 1, corpusRevision: 11),
            Authority(account: owner.account, server: owner.server, epoch: 1, corpusRevision: 12)
        ] {
            let mixed = NativeSessionIdentity(authority: authority, access: owner.access,
                                              deviceID: owner.deviceID, deviceSessionID: owner.deviceSessionID)
            await fixture.ready(mixed)
            let session = try XCTUnwrap(fixture.data.featureSession)
            XCTAssertThrowsError(try AccountContext(features: fixture.data.features))
            do {
                _ = try await fixture.data.resolve([ContentId(kind: .movie, mediaId: LibraryFixtures.id(0x101))], in: session)
                XCTFail("The verified login and the grant must agree")
            } catch NativeRequestError.stale {}
        }
        XCTAssertTrue(fixture.json.paths().isEmpty)
    }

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
        let draft = data.features.builder
        draft.idea = "A private draft"
        data.follow(.ready(playback))
        XCTAssertFalse(data.features.builder === draft)
        XCTAssertTrue(data.features.builder.trimmed.isEmpty)
        let current = try XCTUnwrap(data.featureSession)
        XCTAssertFalse(current.fullAccess)
        XCTAssertNotEqual(current, before)
        XCTAssertThrowsError(try data.requireCurrent(before))
        XCTAssertThrowsError(try data.features.verified(owner))
        XCTAssertThrowsError(try data.features.writer(for: current))
        let builder = LiveCollectionBuilder(data: data)
        await builder.prepareDiscovery()
        XCTAssertFalse(builder.supportsDiscovery)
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
