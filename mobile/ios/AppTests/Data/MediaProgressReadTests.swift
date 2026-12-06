import Foundation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// One item's own progress through the shared read that detail labels and
/// Play's resume both use: client-core's fixture answers through the real
/// FerrexConnectFfi export, over a fake session seam.
final class MediaProgressReadTests: XCTestCase {
    /// The watch fixtures' item (`media_progress/*`).
    private var item: String { LibraryFixtures.id(0x401) }

    @MainActor
    func testTheReadDecodesRecordedAbsentRefusedAndStaleAnswers() async throws {
        let server = FakeJSONServer()
        let send: ClientRequestSend = { request in try await server.send(request) }
        let path = MediaProgressRead.path(item)
        XCTAssertEqual(path, "api/v1/media/\(item)/progress")

        server.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
        let recorded = try await MediaProgressRead.read(item, send: send)
        XCTAssertEqual(try recorded.get(), DetailProgress(positionSeconds: 1800, durationSeconds: 7200))
        XCTAssertEqual(server.requests.last?.method, .get)
        XCTAssertEqual(server.requests.last?.evidence, [.reachability, .accessRefusal])

        server.answer(path, corpus: ClientCoreCorpus.mediaProgressNone)
        let absent = try await MediaProgressRead.read(item, send: send)
        XCTAssertNil(try absent.get(), "no progress row reads as nothing")

        server.answer(path, NativeResponse(status: 404, body: Data("Media not found".utf8)))
        let refused = try await MediaProgressRead.read(item, send: send)
        guard case .failure(.response(.NotFound)) = refused else { return XCTFail("a refusal decoded: \(refused)") }

        server.errors[path] = .stale
        let stale = try await MediaProgressRead.read(item, send: send)
        guard case .failure(.transport(.stale)) = stale else { return XCTFail("an ended session's read decoded: \(stale)") }
        XCTAssertEqual(server.paths(), Array(repeating: path, count: 4))
    }
}
