import Foundation
import XCTest
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// What a channel's player asks of a server that restarts. Only the transport and the account are scripted.
@MainActor
final class LiveChannelPlaybackTests: XCTestCase {
    private let commands = "api/v1/channel-mode/commands"
    private let resolve = "api/v1/media/references:resolve"
    private let film = ContentId(kind: .movie, mediaId: LibraryFixtures.id(0x110))
    private let outage = NativeSessionState.failed(.unavailable(server: LibraryFixtures.server, cause: .unreachable,
                                                               cachedContent: true, retryAtUS: nil))

    @MainActor
    private final class Numbers {
        private var last = 0xbe00
        func next() -> String {
            last += 1
            return LibraryFixtures.id(last)
        }
    }

    /// The server's word on the command with this number. Only a title that begins comes with a ticket of its own.
    private func answer(_ number: Int, begins: Bool = false) throws -> NativeResponse {
        var envelope = try XCTUnwrap(JSONSerialization.jsonObject(with: ClientCoreCorpus.channelMode.body) as? [String: Any])
        let data = try XCTUnwrap(envelope["data"] as? [String: Any])
        var mode = try XCTUnwrap(data["mode"] as? [String: Any])
        var entry = try XCTUnwrap((data["sessions"] as? [[String: Any]])?.first)
        var session = try XCTUnwrap(entry["session"] as? [String: Any])
        var ticket = try XCTUnwrap(session["ticket"] as? [String: Any])
        ticket["server_generation"] = 10
        ticket["directive_id"] = LibraryFixtures.id(0xdd2)
        session["ticket"] = ticket
        session["position_ms"] = ticket["resume_position_ms"]
        session["revision"] = 2 + number
        entry["session"] = session
        mode["generation"] = 10
        mode["revision"] = 8 + number
        let directive: Any = begins ? ["kind": "finite", "ticket": ticket] as [String: Any] : NSNull()
        envelope["data"] = [
            "mode": mode, "session": entry, "directive": directive,
            "receipt": ["command_id": LibraryFixtures.id(0xbe00 + number), "mode_revision": 8 + number,
                        "session_revision": 2 + number, "replayed": false, "directive_current": true] as [String: Any],
        ] as [String: Any]
        return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: envelope))
    }

    private func sample(_ sequence: UInt64) -> ChannelSample {
        ChannelSample(engine: 1, sequence: sequence, positionMs: 90_000 + sequence * 10_000, durationMs: 700_000)
    }

    /// The first channel of the corpus plays on this device. Its next command has number 2.
    private func playing() async throws -> (CorpusDataFixture, LiveChannelPlayback) {
        let fixture = CorpusDataFixture(), numbers = Numbers(), root = "api/v1/channels"
        await fixture.ready()
        fixture.data.makeRequestID = { numbers.next() }
        fixture.json.answer(root + "/capabilities", corpus: ClientCoreCorpus.channelCapabilities)
        fixture.json.answer(root, corpus: ClientCoreCorpus.channelDirectory)
        fixture.json.answer("api/v1/channel-mode", corpus: ClientCoreCorpus.channelMode)
        fixture.json.answer(commands, try answer(1, begins: true))
        let features = fixture.data.features
        let directory = try await features.channels(in: XCTUnwrap(fixture.data.featureSession))
        let port = LiveChannelPlayback(features: features, directory: directory, card: directory.cards[0])
        let view = try await port.tune(.resume)
        XCTAssertEqual(view.load, film)
        return (fixture, port)
    }

    private func assertAway<Value>(line: UInt = #line, _ ask: @MainActor () async throws -> Value) async {
        do {
            _ = try await ask()
            XCTFail("Nobody answered", line: line)
        } catch ChannelDeliveryError.away {
        } catch {
            XCTFail("\(error)", line: line)
        }
    }

    func testACommandThatNobodyAnsweredIsSentAgainAsItWas() async throws {
        let (fixture, port) = try await playing()
        fixture.json.answer(commands, FakeJSONServer.silence, FakeJSONServer.silence, try answer(2), try answer(3))
        await assertAway { try await port.control(.checkpoint, sample: self.sample(1)) }
        await assertAway { try await port.again() }
        do {
            _ = try await port.control(.exit, sample: nil)
            XCTFail("The open command comes first")
        } catch ChannelDeliveryError.changed {}
        let kept = try await port.again()
        XCTAssertNil(kept.load)
        XCTAssertEqual(kept.session.phase, .playing)
        _ = try await port.control(.checkpoint, sample: sample(2))
        let bodies = fixture.json.requests.filter { $0.path == commands }.map(\.body)
        XCTAssertEqual(bodies.count, 5)
        XCTAssertEqual(bodies[1], bodies[2])
        XCTAssertEqual(bodies[2], bodies[3])
        XCTAssertNotEqual(bodies[3], bodies[4])
    }

    /// A server that is there has decided, also where it has a trouble of its own.
    func testACommandThatTheServerDeclinesIsNotSentAgain() async throws {
        for status in [409, 500, 503] {
            let (fixture, port) = try await playing()
            fixture.json.answer(commands, NativeResponse(status: status))
            do {
                _ = try await port.control(.checkpoint, sample: sample(1))
                XCTFail("The server declined it with \(status)")
            } catch is ResponseError {}
            do {
                _ = try await port.again()
                XCTFail("Nothing stays open after \(status)")
            } catch ChannelDeliveryError.changed {}
            XCTAssertEqual(fixture.json.count(commands), 2)
        }
    }

    func testWhatPlaysGoesOnInTheSessionThatFollowsAnOutage() async throws {
        let (fixture, port) = try await playing()
        let before = try XCTUnwrap(fixture.data.featureSession)
        fixture.data.follow(outage)
        await assertAway { try await port.control(.checkpoint, sample: self.sample(1)) }
        await assertAway { try await port.resolve(self.film) }
        XCTAssertEqual(fixture.json.count(commands), 1, "there is nobody to ask")
        fixture.json.answer(commands, try answer(2))
        await fixture.ready()
        XCTAssertNotEqual(fixture.data.featureSession, before)
        let kept = try await port.again()
        XCTAssertEqual(kept.session.phase, .playing)

        // Lost and back again while a command is on its way: its answer is dropped.
        fixture.json.answer(commands, try answer(3))
        fixture.json.held = [commands]
        let later = sample(2)
        let asked = Task { @MainActor in try await port.control(.checkpoint, sample: later) }
        await fixture.json.waitForHeldRequest()
        fixture.data.follow(outage)
        await fixture.ready()
        fixture.json.release()
        await assertAway { try await asked.value }
        _ = try await port.again()
        XCTAssertEqual(fixture.json.count(commands), 4)

        port.finished(uncertain: true)
        XCTAssertTrue(fixture.data.features.channelGuide.uncertainPlayback, "the guide of now hears of it")
    }

    func testAChannelDoesNotWaitOnceTheAccountIsGone() async throws {
        let (fixture, port) = try await playing()
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        do {
            _ = try await port.control(.exit, sample: nil)
            XCTFail("Nobody is signed in")
        } catch NativeRequestError.stale {}
        XCTAssertEqual(fixture.json.count(commands), 1)
    }

    /// The library is asked for a title that no film or episode page has. Without a session there is nobody to ask, and
    /// that says nothing about the title.
    func testATitleOfTheLibraryWaitsForTheServerAsWell() async throws {
        let fixture = CorpusDataFixture(), directory = "api/v1/catalog/libraries"
        await fixture.ready()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        defer { withExtendedLifetime(store) {} }
        store.features = fixture.data.features
        store.bind(try XCTUnwrap(fixture.data.featureSession).scope.authority)
        let harness = PlayerHarness(), port = ChannelPortDouble()
        port.invalidRoute = true
        port.finite = true
        harness.controller.libraryStore = store
        harness.controller.patience = .init(pauses: [.milliseconds(20)], limit: .seconds(30))
        fixture.data.follow(outage)
        XCTAssertTrue(harness.controller.playChannel(.resume, title: "Evenings", caller: PlayerHarness.caller, port: port))
        try await playerEventually("it looks for the server") { harness.owner.looks >= 2 }
        XCTAssertTrue(harness.controller.awaitsServer)
        XCTAssertEqual(fixture.json.count(directory), 0)

        fixture.json.errors[directory] = .unreachable
        await fixture.ready()
        try await playerEventually("it asks the library again") { fixture.json.count(directory) >= 2 }
        XCTAssertTrue(harness.controller.awaitsServer)
        XCTAssertTrue(port.writes.isEmpty)

        fixture.json.errors = [:]
        try await playerEventually("the library does not have it") { !port.finished.isEmpty }
        XCTAssertEqual(port.writes.map(\.0), [.loadFailed])
        XCTAssertFalse(harness.controller.awaitsServer)
        harness.controller.close()
    }

    func testDetailsThatNobodyGaveAreNoMissingTitle() async throws {
        let (fixture, port) = try await playing()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let found = FakeJSONServer.response(ClientCoreCorpus.movieReference), silence = FakeJSONServer.silence
        fixture.json.answer(resolve, silence)
        await assertAway { try await port.resolve(self.film) }
        // The server went away after it had found the title.
        fixture.json.answer(resolve, found, silence, silence)
        await assertAway { try await port.resolve(self.film) }
        fixture.json.answer(resolve, NativeResponse(status: 503))
        do {
            _ = try await port.resolve(film)
            XCTFail("The server gave no title")
        } catch ChannelDeliveryError.away {
            XCTFail("The server itself declined it")
        } catch {}
        // It is there, and cannot give the details.
        fixture.json.answer(resolve, found, NativeResponse(status: 500), found)
        do {
            _ = try await port.resolve(film)
            XCTFail("There is nothing to play")
        } catch ChannelDeliveryError.changed {}
        fixture.json.answer(resolve, found)
        let (subject, title) = try await port.resolve(film)
        XCTAssertEqual(subject.media, film.mediaId)
        XCTAssertEqual(title, "Harbour")
    }
}
