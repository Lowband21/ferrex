import XCTest
import FerrexRemoteCoreFfi
@testable import FerrexClient

@MainActor
final class RestartNoticeTests: XCTestCase {
    private let restarts = "The server is restarting…"
    private let waits = "Waiting for the server…"

    private func makeNotice() -> RestartNotice {
        let notice = RestartNotice()
        notice.pace = .init(short: .milliseconds(40), away: .milliseconds(600), loss: .milliseconds(120))
        return notice
    }

    func testOnlyAPlaybackThatStandsStillNeedsAWord() async throws {
        let notice = makeNotice()
        notice.answered("one")
        notice.begun()
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertNil(notice.words, "what plays goes on")
        notice.playback(stands: true, waits: false)
        XCTAssertNil(notice.words, "and may do so again in a moment")
        try await playerEventually { notice.words == restarts }
        notice.playback(stands: false, waits: false)
        XCTAssertNil(notice.words)

        // It still answers for a moment before it goes.
        notice.begun()
        notice.playback(stands: true, waits: false)
        notice.answered("one")
        XCTAssertTrue(notice.ongoing)
        try await playerEventually { notice.words == restarts }
        notice.answered("two")
        XCTAssertFalse(notice.ongoing)
        XCTAssertNil(notice.words)
    }

    func testAShortStopNeedsNoWord() async throws {
        let notice = makeNotice()
        notice.begun()
        notice.playback(stands: true, waits: true)
        notice.playback(stands: false, waits: true)
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertNil(notice.words)
    }

    func testAServerThatIsAwayWithoutAWordIsWaitedFor() async throws {
        let notice = makeNotice()
        notice.playback(stands: true, waits: true)
        try await playerEventually { notice.words == waits }
        notice.begun()
        XCTAssertEqual(notice.words, restarts)
        try await playerEventually("it does not come back") { notice.words == waits }
        XCTAssertFalse(notice.ongoing)
        notice.playback(stands: true, waits: false)
        XCTAssertNil(notice.words, "a film can load for other reasons")
    }

    func testAPartySpeaksUpOnlyOnceItHasEnded() async throws {
        let notice = makeNotice()
        notice.begun()
        notice.party(.kept, music: false)
        XCTAssertFalse(notice.ongoing)
        XCTAssertNil(notice.words)
        notice.party(.lost, music: false)
        XCTAssertEqual(notice.words,
                       "The server restarted, and that ended the watch party. This screen goes on by itself.")
        try await playerEventually { notice.words == nil }

        // Another account or server has nothing to do with this one.
        notice.party(.lost, music: true)
        XCTAssertEqual(notice.words, "The server restarted, and that ended group listening.")
        notice.forget()
        XCTAssertNil(notice.words)
    }
}
