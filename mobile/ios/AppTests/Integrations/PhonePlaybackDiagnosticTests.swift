import Foundation
import XCTest
@testable import FerrexClient
@testable import FerrexFoundation

@MainActor
final class PhonePlaybackDiagnosticTests: XCTestCase {
    func testPlayerRecordsPhasesWithoutTitlesFileDetailsOrAccountFacts() async throws {
        let log = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
        let harness = PlayerHarness()
        let player = harness.controller
        player.diagnostics = log
        var request = PlayerHarness.request(start: .fromBeginning)
        request.title = "Private library fixture"
        request.subject.file.fileName = "A private title.private-extension"
        player.play(request)
        try await playerEventually { harness.owner.plays.count == 1 }
        harness.owner.phase = .playing
        try await playerEventually { player.status == .playing }
        harness.owner.phase = .buffering
        try await playerEventually { player.status == .buffering }
        harness.owner.phase = .stopped(.unplayable(engine: .primary))
        try await playerEventually { if case .failed = player.status { return true }; return false }
        player.close()

        let snapshot = log.snapshot()
        XCTAssertEqual(snapshot.counts.playbackWarnings, 1)
        XCTAssertEqual(snapshot.counts.playbackErrors, 1)
        let archive = try snapshot.archive()
        for fact in [request.title, "private-extension", "PRIVATE-EXTENSION", "A private title", "h264", "dca",
                     request.subject.file.id, request.subject.media, CorpusSession.account, CorpusSession.server] {
            XCTAssertNil(archive.range(of: Data(fact.utf8)))
        }
        let stream = try XCTUnwrap(snapshot.files().first { $0.0 == "logs/playback-log.txt" })
        let lines = String(decoding: stream.1, as: UTF8.self).split(separator: "\n")
        XCTAssertTrue(lines.contains("info playbackPlaying"))
        XCTAssertTrue(lines.contains("warning playbackBuffering"))
        XCTAssertTrue(lines.contains("error playbackFailed"))
        XCTAssertEqual(lines.last, "info playbackStopped")
    }
}
