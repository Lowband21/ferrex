import Foundation
import XCTest
import FerrexFoundation
@testable import FerrexClient

@MainActor
final class StoryPreferenceTests: XCTestCase {
    private let path = "api/v1/story/settings"

    private func answer(_ enabled: Bool) -> NativeResponse {
        let json = #"{"status":"success","data":{"enabled":\#(enabled)}}"#
        return NativeResponse(status: 200, body: Data(json.utf8))
    }

    private func account(_ session: SettingsFakeSession, _ fixture: CorpusDataFixture) -> AccountSettingsModel {
        let model = AccountSettingsModel(dependencies: .init(session: session, account: fixture.data.features))
        model.bindAccountIfNeeded()
        return model
    }

    func testAccountCanEnableAndEraseWithoutAPlayableTitleAndRefreshExpiresAConfirmation() async throws {
        let fixture = CorpusDataFixture()
        fixture.library.libraries = []
        let identity = CorpusSession.identity(permitted: [])
        await fixture.ready(identity)
        let model = account(SettingsFakeSession(state: .ready(identity)), fixture)
        let preference = try XCTUnwrap(StoryPreference(model: model))
        fixture.json.answer(path, answer(false), answer(true), answer(true), answer(false))
        await preference.load()
        guard case .choice(let off) = preference.state else { return XCTFail("Missing Story setting") }
        XCTAssertFalse(off.enabled)
        await preference.setEnabled(true, from: off)
        guard case .choice(let on) = preference.state else { return XCTFail("Missing erase action") }
        XCTAssertTrue(on.enabled)
        await preference.load()
        guard case .choice(let current) = preference.state else { return XCTFail("Missing refreshed setting") }
        await preference.setEnabled(false, from: on)
        XCTAssertEqual(preference.state, .choice(current))
        await preference.setEnabled(false, from: current)
        guard case .choice(let erased) = preference.state else { return XCTFail("Missing erase result") }
        XCTAssertFalse(erased.enabled)
        let requests = fixture.json.requests
        XCTAssertEqual(requests.map(\.method), [.get, .put, .get, .put])
        XCTAssertTrue(requests.allSatisfy { $0.path == path && $0.query.isEmpty })
        XCTAssertEqual(requests.map(\.replayAfterRefresh), [true, false, true, false])
        for (request, expected) in zip(requests.filter({ $0.method == .put }), [true, false]) {
            guard case .json(let body) = request.body else { return XCTFail("Expected JSON") }
            XCTAssertEqual(try JSONDecoder().decode([String: Bool].self, from: body), ["enabled": expected])
        }
    }

    func testPINOfflineMismatchAndOldServerCannotOfferChanges() async throws {
        let fixture = CorpusDataFixture()
        let identity = CorpusSession.identity()
        let pin = NativeSessionIdentity(authority: identity.authority, access: identity.access,
                                        deviceID: identity.deviceID, deviceSessionID: identity.deviceSessionID,
                                        scope: .playback)
        await fixture.ready(pin)
        let session = SettingsFakeSession(state: .ready(pin))
        let model = account(session, fixture)
        XCTAssertNil(StoryPreference(model: model))
        session.state = .ready(identity)
        model.bindAccountIfNeeded()
        XCTAssertNil(StoryPreference(model: model))
        await fixture.ready(identity)
        let preference = try XCTUnwrap(StoryPreference(model: model))
        await preference.load() // A server without Story returns 404.
        XCTAssertEqual(preference.state, .hidden)
        fixture.json.answer(path, answer(true))
        await preference.load()
        guard case .choice(let on) = preference.state else { return XCTFail("Expected active setting") }
        session.state = .connecting(server: identity.server)
        XCTAssertEqual(preference.state, .hidden)
        await preference.setEnabled(false, from: on)
        XCTAssertNil(StoryPreference(model: model))
        XCTAssertEqual(fixture.json.requests.map(\.method), [.get, .get])
    }

    func testAnUnconfirmedEraseRequiresAReadAndCannotRepeat() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let model = account(SettingsFakeSession(state: .ready(CorpusSession.identity())), fixture)
        let preference = try XCTUnwrap(StoryPreference(model: model))
        fixture.json.answer(path, answer(true), answer(true), answer(false))
        await preference.load()
        guard case .choice(let on) = preference.state else { return XCTFail("Expected active setting") }
        await preference.setEnabled(false, from: on) // A contradictory echo is not confirmation.
        XCTAssertEqual(preference.state, .uncertain)
        await preference.setEnabled(false, from: on)
        await preference.load()
        guard case .choice(let status) = preference.state else { return XCTFail("Expected reconciled setting") }
        XCTAssertFalse(status.enabled)
        XCTAssertEqual(fixture.json.requests.map(\.method), [.get, .put, .get])
    }

    func testReconnectDiscardsAnswersAndEraseChoicesEvenWhenTheSameAccountReturns() async throws {
        let fixture = CorpusDataFixture()
        let identity = CorpusSession.identity()
        await fixture.ready(identity)
        let session = SettingsFakeSession(state: .ready(identity))
        let model = account(session, fixture)
        let preference = try XCTUnwrap(StoryPreference(model: model))
        fixture.json.answer(path, answer(true), answer(false))
        await preference.load()
        guard case .choice(let on) = preference.state else { return XCTFail("Expected active setting") }
        fixture.json.held = [path]
        let write = Task { await preference.setEnabled(false, from: on) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(preference.state, .saving)
        session.state = .connecting(server: identity.server)
        fixture.data.follow(session.state)
        model.bindAccountIfNeeded()
        session.state = .ready(identity)
        fixture.data.follow(session.state)
        model.bindAccountIfNeeded()
        fixture.json.release()
        await write.value
        XCTAssertEqual(preference.state, .hidden)
        await preference.setEnabled(false, from: on)
        XCTAssertNotNil(StoryPreference(model: model))
        XCTAssertEqual(fixture.json.requests.map(\.method), [.get, .put])
    }
}
